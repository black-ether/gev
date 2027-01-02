//! Embedded-only transport. Only the writer constructs or destroys storage.
use super::*;
use std::sync::{
    atomic::{AtomicBool, AtomicU8},
    mpsc::{self, Receiver, SyncSender},
};

// Private creation and writer-thread startup can exceed the old 100 ms
// window under concurrent test processes. Keep the bounded wait, but give
// host-side startup a realistic budget; late readiness is still abandoned.
const READY: Duration = Duration::from_secs(5);
const SLOTS: usize = 64;
static BUSY: AtomicBool = AtomicBool::new(false);

struct Permit(&'static AtomicBool);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct Pipe<T> {
    sender: SyncSender<T>,
    done: Receiver<bool>,
    finished: Arc<AtomicBool>,
    dir: PathBuf,
}

// A successful send of readiness does not authorize recording. Only the
// caller can accept, and it owns the sole sender until that decision.
fn launch<T: Send + 'static, S>(
    busy: &'static AtomicBool,
    budget: Duration,
    open: impl FnOnce() -> Option<(PathBuf, S)> + Send + 'static,
    drain: impl FnOnce(S, Receiver<T>) -> bool + Send + 'static,
) -> Option<Pipe<T>> {
    launch_with(
        busy,
        budget,
        open,
        drain,
        |builder, run| builder.spawn(run).map(drop),
    )
}

// Separate the two fallible edges for deterministic bootstrap tests.
fn launch_with<T: Send + 'static, S>(
    busy: &'static AtomicBool,
    budget: Duration,
    open: impl FnOnce() -> Option<(PathBuf, S)> + Send + 'static,
    drain: impl FnOnce(S, Receiver<T>) -> bool + Send + 'static,
    spawn: impl FnOnce(std::thread::Builder, Box<dyn FnOnce() + Send>) -> io::Result<()>,
) -> Option<Pipe<T>> {
    busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .ok()?;
    let permit = Permit(busy);
    let (sender, rx) = mpsc::sync_channel(SLOTS);
    let (ready, start) = mpsc::sync_channel(1);
    let (finish, done) = mpsc::sync_channel(1);
    let finished = Arc::new(AtomicBool::new(false));
    let finish_done = finished.clone();
    const PENDING: u8 = 0;
    const ACCEPTED: u8 = 1;
    const ABANDONED: u8 = 2;
    let decision = Arc::new(AtomicU8::new(PENDING));
    let late = decision.clone();
    let before = Instant::now();
    let builder = std::thread::Builder::new()
        .name("ailog".into())
        .stack_size(1024 * 1024);
    spawn(
        builder,
        Box::new(move || {
            let Some((dir, storage)) = open() else { return };
            if late.load(Ordering::Acquire) == ABANDONED || ready.send(dir).is_err() {
                return;
            }
            let ok = drain(storage, rx);
            drop(permit);
            let _ = finish.send(ok);
            finish_done.store(true, Ordering::Release);
        }),
    )
    .ok()?;
    let dir = start.recv_timeout(budget.saturating_sub(before.elapsed()));
    let result = if dir.is_ok() { ACCEPTED } else { ABANDONED };
    decision
        .compare_exchange(PENDING, result, Ordering::AcqRel, Ordering::Acquire)
        .ok()?;
    if result == ABANDONED {
        return None;
    }
    Some(Pipe {
        sender,
        done,
        finished,
        dir: dir.ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_is_exclusive_and_drains_after_disconnect() {
        static BUSY: AtomicBool = AtomicBool::new(false);
        let start = || {
            launch(
                &BUSY,
                Duration::from_secs(2),
                || Some(("private".into(), std::thread::current().id())),
                |id, rx| id == std::thread::current().id() && rx.into_iter().eq([1, 2]),
            )
        };
        let p = start().unwrap();
        assert_eq!(p.dir, Path::new("private"));
        assert!(start().is_none());
        p.sender.try_send(1).unwrap();
        p.sender.try_send(2).unwrap();
        drop(p.sender);
        assert_eq!(p.done.recv_timeout(Duration::from_secs(2)), Ok(true));
        assert!(!BUSY.load(Ordering::Acquire));
    }
}

use std::io::{self, Write};
const MIB: usize = 1024 * 1024;
const FOOTER: usize = 8192;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Ordinary,
    Lifecycle,
    Footer,
}

#[derive(Default, Copy, Clone)]
struct Usage {
    slots: usize,
    bytes: usize,
}

impl Usage {
    fn add(self, n: usize, slots: usize, bytes: usize) -> Option<Self> {
        let next = Self {
            slots: self.slots.checked_add(1)?,
            bytes: self.bytes.checked_add(n)?,
        };
        (next.slots <= slots && next.bytes <= bytes).then_some(next)
    }
    fn release(&mut self, n: usize) {
        self.slots -= 1;
        self.bytes -= n;
    }
}

// Disjoint footer pool, allocated once before accepting any traffic.
#[derive(Default)]
struct Ledger {
    regular: Usage,
    ordinary: Usage,
    footer: Usage,
}
type Credits = Arc<Mutex<Ledger>>;

struct Charge {
    ledger: Credits,
    class: Class,
    bytes: usize,
}

impl Charge {
    fn reserve(ledger: &Credits, class: Class, n: usize) -> Option<Self> {
        let mut l = ledger.lock().ok()?;
        if class == Class::Footer {
            if n > FOOTER {
                return None;
            }
            l.footer = l.footer.add(n, 2, 2 * FOOTER)?;
        } else {
            let all = l.regular.add(n, SLOTS - 2, 4 * MIB - 2 * FOOTER)?;
            if class == Class::Ordinary {
                l.ordinary = l.ordinary.add(n, 56, 3 * MIB)?;
            }
            l.regular = all;
        }
        Some(Self {
            ledger: ledger.clone(),
            class,
            bytes: n,
        })
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        let mut l = self.ledger.lock().unwrap_or_else(|e| e.into_inner());
        if self.class == Class::Footer {
            l.footer.release(self.bytes);
        } else {
            l.regular.release(self.bytes);
            if self.class == Class::Ordinary {
                l.ordinary.release(self.bytes);
            }
        }
    }
}

// Layout: filename | payload | common event prefix | success tail | failure tail.
// No allocations in the consumer. Field order releases storage before credit.
struct Unit {
    data: Vec<u8>,
    name: usize,
    payload: usize,
    success: usize,
    failure: usize,
    error_count: Option<usize>,
    progress: Progress,
    omitted: bool,
    _charge: Charge,
}

impl Unit {
    fn new(ledger: &Credits, class: Class, size: usize) -> Option<Self> {
        let charge = Charge::reserve(ledger, class, size)?;
        let mut data = Vec::new();
        data.try_reserve_exact(size).ok()?;
        Some(Self {
            data,
            name: 0,
            payload: 0,
            success: 0,
            failure: 0,
            error_count: None,
            progress: Progress::default(),
            omitted: false,
            _charge: charge,
        })
    }
}

impl Write for Unit {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self._charge.bytes - self.data.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Counter(usize, usize);
impl Default for Counter {
    fn default() -> Self {
        Self(0, 4 * MIB)
    }
}
impl Write for Counter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .filter(|v| *v <= self.1)
            .ok_or(io::ErrorKind::FileTooLarge)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

trait Destination {
    type Sidecar: Write;
    fn create_sidecar(&mut self, name: &str) -> io::Result<Self::Sidecar>;
    fn close_sidecar(&mut self, file: Self::Sidecar) -> io::Result<()>;
    fn payload(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let mut file = self.create_sidecar(name)?;
        file.write_all(data)?;
        file.flush()?;
        self.close_sidecar(file)
    }
    fn prepare_finish(&mut self) {}
    fn finish(self) -> io::Result<()>
    where
        Self: Sized;
    fn events(&mut self) -> &mut dyn Write;
}

// Numeric producer snapshot travels in the fixed channel slot. Stream its
// suffix directly, so even already queued rows reflect earlier disk faults.
#[derive(Clone, Copy, Default)]
struct Progress {
    seq: u64,
    shell: bool,
    first: Option<u64>,
    dropped: u64,
    suppressed: u64,
    omitted: u64,
    details: u64,
    open_requests: usize,
    open_executions: usize,
    unfinished_turns: usize,
    shutdown_losses: u64,
}

impl Progress {
    fn advance(&mut self) {
        self.seq = self.seq.saturating_add(1);
    }
    fn lost(&mut self) {
        self.first.get_or_insert(self.seq);
    }
    fn drop_event(&mut self, suppressed: bool) {
        self.lost();
        self.dropped += 1;
        self.suppressed += u64::from(suppressed);
    }
    fn suffix(self, out: &mut dyn Write, disk: &DiskLoss) -> io::Result<()> {
        let first = self.first.into_iter().chain(disk.first).min();
        if self.shell || first.is_some() {
            write!(out, ",\"record_seq\":{}", self.seq)?;
        }
        if let Some(first) = first {
            write!(out, ",\"recording_incomplete\":true,\"first_loss_seq\":{first},\"dropped_events\":{},\"suppressed_ends\":{},\"omitted_payloads\":{},\"payload_write_failures\":{},\"incomplete_details\":{},\"open_requests\":{},\"open_executions\":{},\"unfinished_turns\":{},\"shutdown_losses\":{}",
                self.dropped, self.suppressed, self.omitted + disk.failed, disk.failed,
                self.details, self.open_requests, self.open_executions, self.unfinished_turns, self.shutdown_losses)?;
        }
        out.write_all(b"}\n")
    }
}

#[derive(Default)]
struct DiskLoss {
    first: Option<u64>,
    failed: u64,
}

/// First recording error, for diagnosis: operation, error kind and
/// path only — never file contents. Shared by producer, drain
/// worker and the close receipt so a `Degraded` result can say
/// which operation produced it.
pub(super) type FirstError = Arc<Mutex<Option<String>>>;

pub(super) fn record_first_error(slot: &FirstError, detail: String) {
    if let Ok(mut held) = slot.lock() {
        if held.is_none() {
            *held = Some(detail);
        }
    }
}

fn publish(
    storage: &mut impl Destination,
    u: &Unit,
    errors: &AtomicU64,
    first_error: &FirstError,
    disk: &mut DiskLoss,
) -> io::Result<()> {
    let bytes = &u.data;
    let payload_result = if u.name != 0 {
        let name = std::str::from_utf8(&bytes[..u.name])
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData));
        match name {
            Ok(name) => storage
                .payload(name, &bytes[u.name..u.payload])
                .map_err(|error| (name.to_string(), error)),
            Err(error) => Err(("<invalid payload name>".to_string(), error)),
        }
    } else {
        Ok(())
    };
    let out = storage.events();
    if let Err((name, error)) = payload_result {
        errors.fetch_add(1, Ordering::Relaxed);
        record_first_error(
            first_error,
            format!(
                "payload write failed: kind={:?} os_error={:?} path=payloads/{name}",
                error.kind(),
                error.raw_os_error()
            ),
        );
        out.write_all(&bytes[u.payload..u.success])?;
        disk.first.get_or_insert(u.progress.seq);
        disk.failed += 1;
        out.write_all(&bytes[u.failure..bytes.len() - 2])?;
    } else {
        out.write_all(&bytes[u.payload..u.failure - 2])?;
    }
    u.progress.suffix(out, disk)?;
    out.flush()
}

fn drain(
    mut storage: impl Destination,
    rx: Receiver<Unit>,
    errors: &AtomicU64,
    first_error: &FirstError,
) -> bool {
    let mut disk = DiskLoss::default();
    for mut unit in rx {
        // Sidecars can fail after seal. Fill the producer's fixed-width
        // JSON number only after all earlier units have been processed.
        if let Some(offset) = unit.error_count {
            let field = &mut unit.data[offset..offset + 20];
            if write!(&mut &mut field[..], "{:20}", errors.load(Ordering::Acquire)).is_err() {
                errors.fetch_add(1, Ordering::Relaxed);
                record_first_error(
                    first_error,
                    "error-count field format failed".to_string(),
                );
                return false;
            }
        }
        if unit.error_count.is_some() {
            storage.prepare_finish();
        }
        if let Err(error) = publish(&mut storage, &unit, errors, first_error, &mut disk) {
            errors.fetch_add(1, Ordering::Relaxed);
            record_first_error(
                first_error,
                format!(
                    "events write failed: kind={:?} os_error={:?} path=events.jsonl",
                    error.kind(),
                    error.raw_os_error()
                ),
            );
            return false;
        }
    }
    if let Err(error) = storage.finish() {
        errors.fetch_add(1, Ordering::Relaxed);
        record_first_error(
            first_error,
            format!(
                "events close failed: kind={:?} os_error={:?} path=events.jsonl",
                error.kind(),
                error.raw_os_error()
            ),
        );
        return false;
    }
    true
}

#[cfg(test)]
mod accounting {
    use super::*;
    #[test]
    fn bytes_slots_and_inflight_are_independent() {
        let l = Credits::default();
        let (tx, rx) = mpsc::sync_channel(SLOTS);
        tx.try_send(Unit::new(&l, Class::Ordinary, 3 * MIB).unwrap())
            .unwrap();
        let held = rx.recv().unwrap();
        assert!(Unit::new(&l, Class::Ordinary, 1).is_none());
        assert!(Unit::new(&l, Class::Lifecycle, usize::MAX).is_none());
        let other = Unit::new(&l, Class::Lifecycle, MIB - 2 * FOOTER).unwrap();
        assert!(Unit::new(&l, Class::Lifecycle, 1).is_none());
        drop((held, other));
        for i in 0..62 {
            if i == 56 {
                assert!(Unit::new(&l, Class::Ordinary, 1).is_none());
            }
            let class = if i < 56 {
                Class::Ordinary
            } else {
                Class::Lifecycle
            };
            tx.try_send(Unit::new(&l, class, 1).unwrap()).unwrap();
        }
        assert!(Unit::new(&l, Class::Lifecycle, 0).is_none());
        for _ in 0..2 {
            tx.try_send(Unit::new(&l, Class::Footer, FOOTER).unwrap())
                .unwrap();
        }
        assert!(Unit::new(&l, Class::Footer, 1).is_none());
        drop(rx);
        let ledger = l.lock().unwrap();
        assert_eq!(
            ledger.regular.bytes + ledger.footer.bytes + ledger.ordinary.slots,
            0
        );
    }
}

#[cfg(unix)]
#[path = "embedded/unix.rs"]
mod native;
#[cfg(windows)]
#[path = "embedded/windows.rs"]
mod native;

use std::fs::File;
use std::path::Component;
const DENIED: io::ErrorKind = io::ErrorKind::PermissionDenied;

struct Files {
    native: Option<native::Root>,
    payloads: Option<File>,
    events: File,
}

fn absolute(path: &Path) -> io::Result<PathBuf> {
    if path.as_os_str().is_empty()
        || path.as_os_str().len() > 4096
        || path.components().any(|c| c == Component::ParentDir)
    {
        return Err(DENIED.into());
    }
    if path.is_absolute() {
        return Ok(path.into());
    }
    if path.has_root() || matches!(path.components().next(), Some(Component::Prefix(_))) {
        return Err(DENIED.into());
    }
    Ok(std::env::current_dir()?.join(path))
}

impl Files {
    fn open(base: &Path, session: &str) -> io::Result<(PathBuf, Self)> {
        let base = absolute(base)?;
        if base.as_os_str().len() > 4096 || base.components().count() > 128 {
            return Err(DENIED.into());
        }
        let mut native = native::Root::open(&base)?;
        for component in base.components() {
            if let Component::Normal(name) = component {
                native.descend(name, false)?;
            }
        }
        native.descend(session.as_ref(), true)?;
        let parent = native.parent();
        let payloads = native.create(parent, "payloads", true)?;
        let events = native.create(parent, "events.jsonl", false)?;
        Ok((
            base.join(session),
            Self {
                native: Some(native),
                payloads: Some(payloads),
                events,
            },
        ))
    }
}

impl Destination for Files {
    type Sidecar = File;
    fn create_sidecar(&mut self, name: &str) -> io::Result<File> {
        self.native
            .as_ref()
            .expect("private root remains open while writing")
            .create(
                self.payloads
                    .as_ref()
                    .expect("payload directory remains open while writing"),
                name,
                false,
            )
    }
    fn close_sidecar(&mut self, file: File) -> io::Result<()> {
        native::close(file)
    }
    fn prepare_finish(&mut self) {
        // Session_end is the final unit. Release every auxiliary handle before
        // it becomes visible so only the events close and completion signal
        // remain after the flush.
        self.payloads.take();
        self.native.take();
    }
    fn finish(self) -> io::Result<()> {
        let Files { native, payloads, events } = self;
        drop(payloads);
        drop(native);
        native::close(events)
    }
    fn events(&mut self) -> &mut dyn Write {
        &mut self.events
    }
}

#[test]
fn exclusive_private_files() {
    let tmp = crate::temp::TestDir::new("embedded");
    #[cfg(unix)]
    let base = tmp.canonicalize().unwrap().join("logs");
    #[cfg(windows)]
    let base = tmp.join("logs");
    let (dir, mut files) = Files::open(&base, "fresh").unwrap();
    assert!(Files::open(&base, "fresh").is_err());
    files.payload("a.txt", b"original").unwrap();
    assert!(files.payload("a.txt", b"replacement").is_err());
    assert_eq!(
        std::fs::read(dir.join("payloads/a.txt")).unwrap(),
        b"original"
    );
    assert!(std::fs::read(dir.join("events.jsonl")).unwrap().is_empty());
    assert!(Files::open(&base.join(".."), "other").is_err());
}
mod encode;
use encode::*;
pub(super) use encode::scrub_diff;

mod state;
#[cfg(feature = "test-support")]
mod fixture;
#[cfg(feature = "test-support")]
pub use fixture::{bootstrap_recording_fixture, RecordingFault};
use serde_json::Value;
use state::Action;
pub(super) use state::Producer;
pub use state::{bootstrap_embedded_logger, RecordingClose, RecordingStatus};
use Class::{Lifecycle, Ordinary};

// Borrow the prepared fields individually. The environment and command
// allocation never become part of the recording queue.
pub(super) struct Start<'a> {
    pub turn: u64,
    pub execution: u64,
    pub origin: (u64, u64),
    pub dispatch: Option<u64>,
    pub invocation: Option<crate::client::InvocationId>,
    pub command: &'a str,
    pub dialect: &'a str,
    pub executable: Option<&'a str>,
    pub cwd: Option<&'a str>,
    pub timeout: u64,
    pub clamped: bool,
    pub process_started: bool,
}

impl Producer {
    fn start(&self, v: &Value) -> bool {
        self.submit("session_start", Lifecycle, Action::Seed(v), None, |e, _| {
            e.members(v, 0)
        })
    }
    pub(super) fn title(&self, title: Option<&str>) {
        self.submit(
            "metadata_update",
            Ordinary,
            Action::Title(title),
            None,
            |e, _| e.optional("title", title.filter(|s| !s.is_empty())),
        );
    }
    pub(super) fn repository(&self, v: Option<&Value>) {
        self.submit(
            "repository_update",
            Ordinary,
            Action::Repository(v),
            None,
            |e, _| e.value("repository", v.unwrap_or(&Value::Null)),
        );
    }
    pub(super) fn turn(
        &self,
        id: u64,
        question: &str,
        target: &TargetInfo,
        effective: Option<&Value>,
        config: Option<(
            &crate::client::AiConfig,
            crate::context::HostPromptKind,
            bool,
        )>,
    ) {
        self.submit(
            "turn_start",
            Lifecycle,
            Action::Turn(
                id,
                config.is_some_and(|(cfg, host, _)| {
                    cfg.capabilities.shell && host != crate::context::HostPromptKind::CliCommand
                }) || effective
                    .and_then(|e| e.pointer("/capabilities/shell"))
                    .and_then(Value::as_bool)
                    == Some(true),
            ),
            None,
            |e, reduced| {
                e.field("turn_id", id)?;
                if reduced {
                    return e.field("details_omitted", true);
                }
                e.text("question", question)?;
                if target.ranges.len() > 65536 {
                    return Err(DENIED.into());
                }
                e.raw(b",\"target\":{\"ranges\":")?;
                e.ranges(&target.ranges)?;
                e.text("kind", target.kind)?;
                e.text("breadcrumb", &target.breadcrumb)?;
                e.raw(b"}")?;
                if let Some((cfg, host, applied)) = &config {
                    e.raw(b",\"effective\":{\"capabilities\":{\"shell\":")?;
                    e.raw(if cfg.capabilities.shell
                        && *host != crate::context::HostPromptKind::CliCommand
                    {
                        b"true"
                    } else {
                        b"false"
                    })?;
                    e.raw(b"}")?;
                    e.text("profile", &cfg.profile_name)?;
                    e.field("profile_source", "file")?;
                    e.text("provider", &cfg.provider_name)?;
                    e.text("model", &cfg.model)?;
                    e.field("context_policy", cfg.context_policy.as_str())?;
                    e.prompt_hash(&cfg.system_prompt_extra)?;
                    e.field(
                        "system_prompt_extra_chars",
                        cfg.system_prompt_extra.chars().count(),
                    )?;
                    e.field("user_prompt_applied", applied)?;
                    e.field("host_prompt_kind", host.as_str())?;
                    e.raw(b"}")?;
                } else if let Some(v) = effective.filter(|v| !v.is_null()) {
                    // Opaque precomputed fingerprints have no trustworthy basis.
                    if v.get("system_prompt_extra_sha256").is_some() {
                        return Err(DENIED.into());
                    }
                    e.value("effective", v)?;
                }
                Ok(())
            },
        );
    }
    pub(super) fn finish(&self, id: u64, outcome: &str, answer_request_id: Option<u64>) {
        self.submit("turn_end", Lifecycle, Action::Finish(id), None, |e, _| {
            e.field("turn_id", id)?;
            e.tag("outcome", outcome)?;
            if let Some(request_id) = answer_request_id {
                e.field("answer_request_id", request_id)?;
            }
            Ok(())
        });
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn request(
        &self,
        t: u64,
        r: u64,
        wire: &[u8],
        body: Option<&Value>,
        provider: &str,
        model: &str,
        url: &str,
        consumes: &[ToolConsumption],
    ) {
        let name = format!("t{t}-r{r}-request.json");
        let payload = body.map_or(Payload::Wire(wire), |v| Payload::Request(v, wire));
        self.submit(
            "request_start",
            Ordinary,
            Action::Request(t, r),
            Some((&name, payload)),
            |e, reduced| {
                e.field("turn_id", t)?;
                e.field("request_id", r)?;
                e.field("bytes", wire.len())?;
                if body.is_some_and(|body| body.get("tools").is_some()) {
                    e.field("protocol", crate::client::NATIVE_SHELL_PROTOCOL)?;
                }
                if !consumes.is_empty() {
                    e.value("consumes", &serde_json::json!(consumes))?;
                }
                if reduced {
                    return e.field("details_omitted", true);
                }
                e.text("provider", provider)?;
                e.text("model", model)?;
                e.text("base_url", url)
            },
        );
    }
    pub(super) fn native_activity(&self, turn: u64, kind: &'static str, fields: &Value) {
        self.submit(kind, Lifecycle, Action::Native(turn), None, |e, _| e.members(fields, 0));
    }

    pub(super) fn edit_applied(&self, turn: u64, name: &str, fields: &Value, diff: Option<&str>) {
        self.submit("edit_applied", Lifecycle, Action::Native(turn),
            Some((name, Payload::Diff(diff))), |e, _| e.members(fields, 0));
    }

    pub(super) fn session_resumed(&self) {
        self.submit("session_resumed", Lifecycle, Action::Resumed, None, |_, _| Ok(()));
    }

    pub(super) fn round_status(&self, fields: &Value) {
        self.submit(
            "round_status",
            Lifecycle,
            Action::Activity,
            None,
            |e, _| e.members(fields, 0),
        );
    }

    pub(super) fn agents_md_loaded(&self, fields: &Value) {
        self.submit(
            "agents_md_loaded",
            Lifecycle,
            Action::Activity,
            None,
            |e, _| e.members(fields, 0),
        );
    }

    pub(super) fn answer(&self, end: &BorrowedEnd, native: Option<&NativeResponseRecord>) -> bool {
        let t = end.turn_id;
        let r = end.request_id;
        let name = format!("t{t}-r{r}-response.json");
        let mut sums = UsageSums::default();
        if let Some(u) = end.usage {
            sums.add(u)
        }
        let side = end.response.map(|(content, reasoning, partial)| {
            (
                name.as_str(),
                Payload::Response(content, reasoning, partial, native, end.narration),
            )
        });
        self.submit(
            "request_end",
            Ordinary,
            Action::Answer(t, r, sums),
            side,
            |e, reduced| {
                e.field("turn_id", t)?;
                e.field("request_id", r)?;
                e.tag("outcome", end.outcome)?;
                e.field("status", end.status)?;
                e.field("duration_ms", end.duration_ms)?;
                if end.host_timing {
                    e.field("duration_source", "host")?;
                }
                e.field("time_to_first_token_ms", end.time_to_first_token_ms)?;
                if let Some(native) = native {
                    e.field("protocol", crate::client::NATIVE_SHELL_PROTOCOL)?;
                    e.optional("finish_reason", native.finish_reason.as_deref())?;
                    e.value("tool_calls", &native.calls)?;
                }
                if end.response.is_none() {
                    e.field("response", ())?
                }
                if reduced {
                    e.field("details_omitted", true)?;
                    if end.usage.is_some() {
                        e.field("usage_status", "omitted")?;
                    }
                    e.field("usage", ())?;
                    return e.field("error", ());
                }
                e.value("usage", end.usage.unwrap_or(&Value::Null))?;
                e.optional("error", end.error)
            },
        )
    }
    pub(super) fn execute(&self, r: Start<'_>) {
        self.submit(
            "execution_start",
            Lifecycle,
            Action::Execute(r.turn, r.execution, r.dispatch.map(|d| (d, r.origin.1))),
            None,
            |e, _| {
                e.field("turn_id", r.turn)?;
                e.field("execution_id", r.execution)?;
                e.field("origin_turn", r.origin.0)?;
                e.field("origin_request", r.origin.1)?;
                if let Some(dispatch) = r.dispatch {
                    e.field("dispatch_id", dispatch)?;
                }
                if let Some(invocation) = r.invocation {
                    e.field("invocation_id", invocation)?;
                }
                e.text("command", r.command)?;
                e.tag("dialect", r.dialect)?;
                e.text("executable", r.executable.ok_or(DENIED)?)?;
                e.text("cwd", r.cwd.ok_or(DENIED)?)?;
                e.field("timeout_s", r.timeout)?;
                e.field("timeout_clamped", r.clamped)?;
                e.field("process_started", r.process_started)
            },
        );
    }
    pub(super) fn attempt(
        &self,
        r: &ExecutionAttemptRecord,
        link: Option<(u64, crate::client::InvocationId)>,
    ) -> bool {
        self.submit(
            "execution_attempt",
            Lifecycle,
            Action::Attempt(r.turn_id, r.execution_id),
            None,
            |e, _| {
                e.field("turn_id", r.turn_id)?;
                e.field("execution_id", r.execution_id)?;
                e.field("executed", false)?;
                if let Some((request, invocation)) = link {
                    e.field("origin_turn", r.turn_id)?;
                    e.field("origin_request", request)?;
                    e.field("invocation_id", invocation)?;
                }
                e.tag("disposition", &r.disposition)?;
                e.text("reason", &r.reason)
            },
        )
    }
    pub(super) fn end(
        &self,
        r: &ExecutionEndRecord,
        extra: Option<crate::exec::terminal::Evidence<'_>>,
    ) -> bool {
        self.submit(
            "execution_end",
            Lifecycle,
            Action::End(
                r.turn_id,
                r.execution_id,
                r.duration_ms,
                extra.as_ref().map(|x| (x.dispatch, x.request)),
            ),
            None,
            |e, _| {
                e.field("turn_id", r.turn_id)?;
                e.field("execution_id", r.execution_id)?;
                e.tag("outcome", &r.outcome)?;
                e.field("exit_code", r.exit_code)?;
                e.field("duration_ms", r.duration_ms)?;
                e.field("raw_bytes_observed", r.raw_bytes_observed)?;
                e.field("sanitised_bytes_produced", r.sanitised_bytes_produced)?;
                e.field("retained_bytes", r.retained_bytes)?;
                e.field("omitted_bytes", r.omitted_bytes)?;
                e.field("sanitised_lines_produced", r.sanitised_lines_produced)?;
                e.field("retained_lines", r.retained_lines)?;
                e.field("omitted_lines", r.omitted_lines)?;
                e.tag("cleanup", &r.cleanup)?;
                e.tag("capture_status", &r.capture_status)?;
                let Some(x) = &extra else {
                    return e.tag("artifact_status", &r.artifact_status);
                };
                let o = x.observation;
                e.field("dispatch_id", x.dispatch)?;
                e.field("origin_turn", r.turn_id)?;
                e.field("origin_request", x.request)?;
                if let Some(invocation) = x.invocation {
                    e.field("invocation_id", invocation)?;
                }
                e.field("timeout_clamped", x.result.timeout_clamped)?;
                e.field("signal", x.result.outcome.signal())?;
                e.optional("detail", x.result.outcome.detail())?;
                e.optional("cleanup_reason", x.result.cleanup.detail())?;
                e.rendered(&o.text)?;
                e.field("truncated", x.result.output.truncated())?;
                e.field("presentation_truncated", o.clipped)?;
                e.field("rendered_bytes", o.text.len())?;
                e.field(
                    "rendered_lines",
                    crate::exec::collector::count_lines(&o.text),
                )?;
                if let Some(s) = x.result.stream {
                    e.raw(b",\"stream\":{")?;
                    e.raw(if s.complete {
                        b"\"complete\":true"
                    } else {
                        b"\"complete\":false"
                    })?;
                    e.field("stop", s.stop.as_str())?;
                    e.field("eof_reached", s.eof_reached)?;
                    e.field("drain_handed_bytes", s.drain_handed_bytes)?;
                    e.field(
                        "drain_discarded_observed_bytes",
                        s.drain_discarded_observed_bytes,
                    )?;
                    e.field(
                        "unobserved_remaining_possible",
                        s.unobserved_remaining_possible,
                    )?;
                    e.raw(b"}")?;
                } else {
                    e.field("stream", ())?;
                }
                if let Some(artifact) = &o.artifact {
                    let value = serde_json::json!(artifact);
                    e.value("artifact", &value)?;
                }
                e.tag("artifact_status", &r.artifact_status)
            },
        )
    }
}
#[cfg(test)]
mod verification;

#[cfg(any(test, feature = "test-support"))]
fn queued() -> (Arc<AiLogger>, RecordingClose, Receiver<Unit>) {
    let (sender, rx) = mpsc::sync_channel(SLOTS);
    let (_, done) = mpsc::sync_channel(1);
    let pipe = Pipe {
        sender,
        dir: PathBuf::new(),
        done,
        finished: Arc::new(AtomicBool::new(false)),
    };
    let (log, close) = state::attach(&new_session_id(), pipe, Arc::default(), Arc::default(), || {
        Some((vec![Some("key-canary-123".into())], serde_json::json!({})))
    })
    .unwrap();
    (log, close, rx)
}

// A paused consumer owns the first in-flight unit until the test observes
// the authoritative join. No filesystem or scheduler timing in this gate.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub struct BlockedRecording {
    pub log: Arc<AiLogger>,
    close: RecordingClose,
    rx: Option<Receiver<Unit>>,
    held: Unit,
    pressure: Vec<Unit>,
}

#[cfg(any(test, feature = "test-support"))]
impl BlockedRecording {
    pub fn new() -> Self {
        let (log, close, rx) = queued();
        let held = rx.recv().unwrap();
        Self {
            log,
            close,
            rx: Some(rx),
            held,
            pressure: vec![],
        }
    }
    pub fn fault(&mut self, stage: &'static str, unwind: bool) {
        let Storage::Embedded(p) = &self.log.storage else {
            unreachable!()
        };
        *p.fault.lock().unwrap() = (stage, unwind);
        self.pressure.clear();
        if stage == "ordinary" {
            while let Some(u) = Unit::new(&p.ledger, Ordinary, 1) {
                self.pressure.push(u);
            }
        }
        if stage == "disconnect" {
            self.rx.take();
        }
        if stage == "full" {
            while let Some(u) = Unit::new(&p.ledger, Lifecycle, 1) {
                self.pressure.push(u);
            }
        }
    }
    pub fn release(self) -> Vec<Value> {
        drop(self.pressure);
        drop(self.close);
        let Some(rx) = self.rx else { return vec![] };
        std::iter::once(self.held)
            .chain(rx)
            .map(|u| {
                let mut bytes = u.data[u.payload..u.failure - 2].to_vec();
                u.progress.suffix(&mut bytes, &DiskLoss::default()).unwrap();
                serde_json::from_slice(&bytes).unwrap()
            })
            .collect()
    }
}

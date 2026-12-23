//! Embedded-only transport. Only the writer constructs or destroys storage.
use super::*;
use std::sync::{
    atomic::AtomicBool,
    mpsc::{self, Receiver, SyncSender},
};

const READY: Duration = Duration::from_millis(100);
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
    busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .ok()?;
    let permit = Permit(busy);
    let (sender, rx) = mpsc::sync_channel(SLOTS);
    let (ready, start) = mpsc::sync_channel(1);
    let (finish, done) = mpsc::sync_channel(1);
    let abandoned = Arc::new(AtomicBool::new(false));
    let late = abandoned.clone();
    let before = Instant::now();
    let worker = std::thread::Builder::new()
        .name("ailog".into())
        .stack_size(1024 * 1024)
        .spawn(move || {
            let Some((dir, storage)) = open() else { return };
            if late.load(Ordering::Acquire) || ready.send(dir).is_err() {
                return;
            }
            let ok = drain(storage, rx);
            drop(permit);
            let _ = finish.send(ok);
        })
        .ok()?;
    drop(worker);
    let dir = start.recv_timeout(budget.saturating_sub(before.elapsed()));
    if dir.is_err() || before.elapsed() >= budget {
        abandoned.store(true, Ordering::Release);
        return None;
    }
    Some(Pipe {
        sender,
        done,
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

#[derive(Default)]
struct Counter(usize);
impl Write for Counter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .filter(|v| *v <= 4 * MIB)
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

trait Destination {
    fn payload(&mut self, name: &str, data: &[u8]) -> io::Result<()>;
    fn events(&mut self) -> &mut dyn Write;
}

fn publish(storage: &mut impl Destination, u: &Unit, errors: &AtomicU64) -> io::Result<()> {
    let bytes = &u.data;
    let failed = u.name != 0
        && storage
            .payload(
                std::str::from_utf8(&bytes[..u.name]).map_err(|_| io::ErrorKind::InvalidData)?,
                &bytes[u.name..u.payload],
            )
            .is_err();
    let out = storage.events();
    if failed {
        errors.fetch_add(1, Ordering::Relaxed);
        out.write_all(&bytes[u.payload..u.success])?;
        out.write_all(&bytes[u.failure..])?;
    } else {
        out.write_all(&bytes[u.payload..u.failure])?;
    }
    out.flush()
}

fn drain(mut storage: impl Destination, rx: Receiver<Unit>, errors: &AtomicU64) -> bool {
    for unit in rx {
        if publish(&mut storage, &unit, errors).is_err() {
            errors.fetch_add(1, Ordering::Relaxed);
            return false;
        }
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
    native: native::Root,
    payloads: File,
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
                native,
                payloads,
                events,
            },
        ))
    }
}

impl Destination for Files {
    fn payload(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let mut file = self.native.create(&self.payloads, name, false)?;
        file.write_all(data)?;
        file.flush()?;
        native::close(file)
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

use super::*;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Weak;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingStatus {
    Complete,
    Degraded,
    Failed,
    Timeout,
}

/// A single host receipt. Surviving traces cannot extend the close deadline.
pub struct RecordingClose {
    logger: Weak<AiLogger>,
    done: Receiver<bool>,
    errors: Arc<AtomicU64>,
}

impl RecordingClose {
    fn seal(&self) {
        if let Some(logger) = self.logger.upgrade() {
            logger.session_end()
        }
    }
    pub fn close(self, deadline: Instant) -> RecordingStatus {
        let deadline = deadline.min(Instant::now() + Duration::from_millis(100));
        self.seal();
        match self
            .done
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(true) if self.errors.load(Ordering::Acquire) == 0 => RecordingStatus::Complete,
            Ok(true) => RecordingStatus::Degraded,
            Err(mpsc::RecvTimeoutError::Timeout) => RecordingStatus::Timeout,
            _ => RecordingStatus::Failed,
        }
    }
}
impl Drop for RecordingClose {
    fn drop(&mut self) {
        self.seal()
    }
}

/// Explicit embedded bootstrap. Return None from the caller's producer
/// when required logging credentials cannot be resolved safely.
pub fn bootstrap_embedded_logger(
    base: &Path,
    id: &str,
    produce: impl FnOnce() -> Option<(Vec<Option<String>>, serde_json::Value)>,
) -> Option<(Arc<AiLogger>, RecordingClose)> {
    bootstrap(base, id, &BUSY, READY, produce)
}

pub(super) fn bootstrap(
    base: &Path,
    id: &str,
    busy: &'static AtomicBool,
    budget: Duration,
    produce: impl FnOnce() -> Option<(Vec<Option<String>>, serde_json::Value)>,
) -> Option<(Arc<AiLogger>, RecordingClose)> {
    if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) || base.as_os_str().len() > 4096
    {
        return None;
    }
    let base = base.to_owned();
    let name = format!("{}-{id}", dir_stamp(SystemTime::now()));
    let errors = Arc::new(AtomicU64::new(0));
    let sink_errors = errors.clone();
    let pipe = launch(
        busy,
        budget,
        move || Files::open(&base, &name).ok(),
        move |files, rx| drain(files, rx, &sink_errors),
    )?;
    attach(id, pipe, errors, produce)
}

pub(super) fn attach(
    id: &str,
    pipe: Pipe<Unit>,
    errors: Arc<AtomicU64>,
    produce: impl FnOnce() -> Option<(Vec<Option<String>>, serde_json::Value)>,
) -> Option<(Arc<AiLogger>, RecordingClose)> {
    let (keys, start) = catch_unwind(AssertUnwindSafe(produce)).ok()??;
    let secrets = SecretSet::new();
    if keys.len() > 512
        || keys
            .iter()
            .flatten()
            .try_fold(0usize, |sum, k| sum.checked_add(k.len()))?
            > 32768
    {
        return None;
    }
    for key in keys {
        secrets.add(key.as_deref())
    }
    let ledger = Credits::default();
    let footer = [
        Unit::new(&ledger, Class::Footer, FOOTER)?,
        Unit::new(&ledger, Class::Footer, FOOTER)?,
    ];
    let producer = Producer {
        state: Mutex::new(State {
            channel: Some((pipe.sender, footer)),
            turns: VecDeque::with_capacity(9),
            ..Default::default()
        }),
        errors: errors.clone(),
        ledger,
        secrets: secrets.clone(),
        id: id.into(),
    };
    if !producer.start(&start) {
        return None;
    }
    let logger = Arc::new(AiLogger {
        dir: pipe.dir,
        session_id: id.into(),
        secrets,
        storage: Storage::Embedded(Box::new(producer)),
    });
    let receipt = RecordingClose {
        logger: Arc::downgrade(&logger),
        done: pipe.done,
        errors,
    };
    Some((logger, receipt))
}

#[derive(Default)]
struct Claim {
    id: u64,
    published: bool,
    ended: bool,
}
struct Turn {
    id: u64,
    agg: TurnAgg,
    closed: bool,
    published: bool,
    requests: Vec<Claim>,
    executions: Vec<Claim>,
}
impl Turn {
    fn unfinished(&self) -> bool {
        !self.closed
            || self
                .requests
                .iter()
                .chain(&self.executions)
                .any(|c| !c.ended)
    }
}
#[derive(Default)]
struct State {
    channel: Option<(SyncSender<Unit>, [Unit; 2])>,
    encoding: usize,
    turns: VecDeque<Turn>,
    watermark: Option<u64>,
    totals: TurnAgg,
    completed: u64,
    disabled: bool,
    metadata: Metadata,
}

pub(in crate::ailog) struct Producer {
    state: Mutex<State>,
    pub(in crate::ailog) errors: Arc<AtomicU64>,
    pub(super) ledger: Credits,
    secrets: SecretSet,
    id: String,
}

// Only fingerprints of the scrubbed projections are retained.
#[derive(Default, Clone, Copy)]
struct Metadata {
    title: Option<[u8; 32]>,
    repository: Option<[u8; 32]>,
}

pub(super) enum Action<'a> {
    #[cfg(test)]
    Plain,
    Seed(&'a Value),
    Title(Option<&'a str>),
    Repository(Option<&'a Value>),
    Turn(u64),
    Finish(u64),
    Request(u64, u64),
    Answer(u64, u64, UsageSums),
    Fetch(u64, u64, u64),
    Execute(u64, u64),
    Attempt(u64, u64),
    End(u64, u64, u64),
}

impl Producer {
    fn loss(&self) {
        self.errors.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn submit(
        &self,
        kind: &'static str,
        class: Class,
        action: Action<'_>,
        side: Option<(&str, Payload<'_>)>,
        fields: impl Fn(&mut Encoder, bool) -> io::Result<()>,
    ) -> bool {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let encode = {
                let mut s = self.state.lock().ok()?;
                let ok = s.channel.is_some() && !s.disabled && s.encoding < 2;
                if ok {
                    s.encoding += 1
                }
                ok
            };
            let mut prepared = None;
            if encode {
                let event = Event {
                    session: &self.id,
                    kind,
                    class,
                    side,
                };
                prepared = Snapshot::get(&self.secrets).and_then(|snap| {
                    let (unit, reduced) = event.prepare(&self.ledger, &snap, &fields)?;
                    let mut update = Metadata::default();
                    match action {
                        Action::Seed(v) => {
                            if let Some(title) = v.get("title") {
                                update.title = Some(snap.title(title.as_str()).ok()?);
                            }
                            if let Some(repository) = v.get("repository") {
                                update.repository = Some(snap.repository(Some(repository)).ok()?);
                            }
                        }
                        Action::Title(title) => update.title = Some(snap.title(title).ok()?),
                        Action::Repository(v) => update.repository = Some(snap.repository(v).ok()?),
                        _ => {}
                    }
                    Some((snap.revision, unit, reduced, update))
                });
            }
            let mut s = self.state.lock().ok()?;
            if encode {
                s.encoding -= 1
            }
            if s.disabled {
                return Some(false);
            }
            let active = s.channel.is_some();
            if !active
                && !matches!(
                    action,
                    Action::Answer(..) | Action::End(..) | Action::Finish(..)
                )
            {
                return Some(false);
            }
            let mut allowed = active;
            let mut start = None;
            let mut amendment = None;
            let mut aggregate = None;
            let State {
                channel,
                turns,
                watermark,
                completed,
                totals,
                metadata,
                ..
            } = &mut *s;
            use Action::*;
            match action {
                #[cfg(test)]
                Plain => {}
                Title(_) | Repository(_) | Seed(_) => {}
                Turn(id) => {
                    if watermark.is_some_and(|n| id <= n) {
                        return Some(false);
                    }
                    *watermark = Some(id);
                    if turns.len() == 9 {
                        if turns.front()?.unfinished() {
                            // Reject the new turn, retaining late terminal rights.
                            self.loss();
                            return Some(false);
                        }
                        turns.pop_front();
                    }
                    turns.push_back(super::state::Turn {
                        id,
                        closed: false,
                        published: false,
                        agg: TurnAgg {
                            started: Some(Instant::now()),
                            ..Default::default()
                        },
                        requests: Vec::with_capacity(24),
                        executions: Vec::with_capacity(17),
                    });
                    start = Some(&mut turns.back_mut()?.published);
                }
                Finish(id) => {
                    let Some(t) = turns.iter_mut().find(|t| t.id == id) else {
                        self.loss();
                        return Some(false);
                    };
                    if t.closed {
                        return Some(false);
                    }
                    t.closed = true;
                    allowed &= t.published;
                    let a = t.agg.clone();
                    *completed += 1;
                    aggregate = Some(a);
                }
                Request(id, _)
                | Answer(id, ..)
                | Fetch(id, ..)
                | Execute(id, _)
                | Attempt(id, _)
                | End(id, ..) => {
                    let Some(t) = turns.iter_mut().find(|t| t.id == id) else {
                        self.loss();
                        return Some(false);
                    };
                    allowed &= t.published;
                    let a = &mut t.agg;
                    match action {
                        Request(_, rid) | Execute(_, rid) | Attempt(_, rid) => {
                            let (claims, max) = if matches!(action, Request(..)) {
                                (&mut t.requests, 24)
                            } else {
                                (&mut t.executions, 17)
                            };
                            if claims.iter().any(|c| c.id == rid) {
                                return Some(false);
                            }
                            if claims.len() == max {
                                self.loss();
                                return Some(false);
                            }
                            let attempt = matches!(action, Attempt(..));
                            if !matches!(action, Request(..)) {
                                a.shell_attempts += 1;
                                a.shell_executions += u64::from(!attempt)
                            }
                            claims.push(Claim {
                                id: rid,
                                published: false,
                                ended: attempt,
                            });
                            start = Some(&mut claims.last_mut()?.published);
                        }
                        Answer(_, rid, ref usage) => {
                            let Some(claim) = t.requests.iter_mut().find(|c| c.id == rid) else {
                                self.loss();
                                return Some(false);
                            };
                            if claim.ended {
                                return Some(false);
                            }
                            claim.ended = true;
                            allowed &= claim.published;
                            a.requests += 1;
                            totals.requests += 1;
                            a.usage.absorb(usage);
                            totals.usage.absorb(usage);
                        }
                        Fetch(_, lines, bytes) => {
                            a.need_rounds += 1;
                            totals.need_rounds += 1;
                            a.fetched_lines = a.fetched_lines.saturating_add(lines);
                            a.fetched_bytes = a.fetched_bytes.saturating_add(bytes);
                        }
                        End(_, eid, duration) => {
                            let Some(claim) = t.executions.iter_mut().find(|c| c.id == eid) else {
                                self.loss();
                                return Some(false);
                            };
                            if claim.ended {
                                return Some(false);
                            }
                            claim.ended = true;
                            allowed &= claim.published;
                            a.shell_duration_ms = a.shell_duration_ms.saturating_add(duration);
                        }
                        _ => unreachable!(),
                    }
                    if t.closed && !matches!(action, Request(..)) {
                        amendment = Some((id, a.clone()))
                    }
                }
            }
            if !active {
                return Some(true);
            }
            // Only fixed-size fields remain. Lock order is state -> revision.
            let mut sent = false;
            if allowed {
                if let Some((revision, mut u, reduced, update)) = prepared {
                    if reduced {
                        self.loss()
                    }
                    if let Some(a) = aggregate {
                        u.data.truncate(u.data.len() - 2);
                        append_totals(&mut u, &a, true).ok()?;
                    }
                    let guard = self.secrets.inner.lock().ok()?;
                    if guard.revision == revision {
                        if matches!(action, Title(_)) && update.title == metadata.title
                            || matches!(action, Repository(_))
                                && update.repository == metadata.repository
                        {
                            return Some(true);
                        }
                        sent = channel.as_ref()?.0.try_send(u).is_ok();
                        if sent {
                            metadata.title = update.title.or(metadata.title);
                            metadata.repository = update.repository.or(metadata.repository);
                        }
                    }
                }
            }
            if let Some(flag) = start {
                *flag = sent
            }
            if !sent {
                self.loss()
            }
            if let Some((id, a)) = amendment.filter(|_| allowed) {
                if !self.amend(&channel.as_ref()?.0, id, kind, &a) {
                    self.loss()
                }
            }
            Some(if kind == "session_start" { sent } else { true })
        }));
        match result {
            Ok(Some(answer)) => answer,
            _ => {
                self.loss();
                self.state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .disabled = true;
                false
            }
        }
    }

    fn amend(&self, tx: &SyncSender<Unit>, id: u64, kind: &str, a: &TurnAgg) -> bool {
        let Some(mut u) = Unit::new(&self.ledger, Class::Lifecycle, 1024) else {
            return false;
        };
        header(&mut u, &self.id, "turn_amend").is_ok()
            && write!(u, ",\"turn_id\":{id},\"reason\":\"late_{kind}\"").is_ok()
            && append_totals(&mut u, a, false).is_ok()
            && tx.try_send(u).is_ok()
    }

    pub(in crate::ailog) fn seal(&self) {
        let result = catch_unwind(AssertUnwindSafe(|| -> io::Result<()> {
            let (tx, [mut health, mut end], incomplete, completed, a) = {
                let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
                let Some((tx, footer)) = s.channel.take() else {
                    return Ok(());
                };
                (
                    tx,
                    footer,
                    s.disabled || s.encoding > 0 || s.turns.iter().any(Turn::unfinished),
                    s.completed,
                    s.totals.clone(),
                )
            };
            if incomplete {
                self.loss();
                header(&mut health, &self.id, "recording_health")?;
                health.write_all(b",\"unfinished\":true}\n")?;
                health.failure = health.data.len();
                if tx.try_send(health).is_err() {
                    self.loss()
                }
            }
            header(&mut end, &self.id, "session_end")?;
            write!(end, ",\"turns\":{completed},\"requests\":{},\"need_rounds\":{},\"usage\":{},\"log_errors\":",
                a.requests,a.need_rounds,a.usage.to_json())?;
            end.error_count = Some(end.data.len());
            writeln!(end, "{:20}}}", self.errors.load(Ordering::Acquire))?;
            end.failure = end.data.len();
            if tx.try_send(end).is_err() {
                self.loss()
            }
            Ok(())
        }));
        if !matches!(result, Ok(Ok(()))) {
            self.loss()
        }
    }
}
fn header(u: &mut Unit, id: &str, kind: &str) -> io::Result<()> {
    write!(
        u,
        "{{\"ts\":\"{}\",\"session_id\":\"{id}\",\"kind\":\"{kind}\"",
        rfc3339_utc(SystemTime::now())
    )
}
fn append_totals(u: &mut Unit, a: &TurnAgg, duration: bool) -> io::Result<()> {
    write!(u,",\"requests\":{},\"need_rounds\":{},\"usage\":{},\"fetched_lines\":{},\"fetched_bytes\":{}",
        a.requests,a.need_rounds,a.usage.to_json(),a.fetched_lines,a.fetched_bytes)?;
    if duration {
        write!(
            u,
            ",\"duration_ms\":{}",
            a.started.map_or(0, |t| t.elapsed().as_millis())
        )?
    }
    if a.shell_attempts > 0 {
        write!(
            u,
            ",\"shell_attempts\":{},\"shell_executions\":{},\"shell_duration_ms\":{}",
            a.shell_attempts, a.shell_executions, a.shell_duration_ms
        )?;
    }
    u.write_all(b"}\n")?;
    u.failure = u.data.len();
    Ok(())
}

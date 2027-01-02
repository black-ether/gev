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
    finished: Arc<AtomicBool>,
    errors: Arc<AtomicU64>,
    first_error: super::FirstError,
}

impl RecordingClose {
    /// The first recording error's operation/kind/path, when one
    /// was recorded. Diagnosis only; contains no file contents.
    pub fn first_error(&self) -> Option<String> {
        self.first_error.lock().ok().and_then(|held| held.clone())
    }

    pub fn begin_close(&self) {
        if let Some(logger) = self.logger.upgrade() {
            logger.session_end()
        }
    }
    pub fn close(self, deadline: Instant) -> RecordingStatus {
        let deadline = deadline.min(Instant::now() + Duration::from_millis(100));
        self.begin_close();
        self.wait(deadline.saturating_duration_since(Instant::now()))
    }

    /// Wait for the sole writer to signal completion without consuming the
    /// receipt. Hosts/tests use this to observe completion before taking the
    /// 100 ms capped close wait.
    pub fn wait_finished(&self, deadline: Instant) -> bool {
        loop {
            if self.finished.load(Ordering::Acquire) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The host begins close before sharing its remaining wait with this receipt.
    pub fn wait(self, remaining: Duration) -> RecordingStatus {
        self.wait_detailed(remaining).0
    }

    /// Wait for the writer to finish and return both the status and the
    /// first diagnosed error (when one was recorded).
    pub fn wait_detailed(self, remaining: Duration) -> (RecordingStatus, Option<String>) {
        let result = self.done.recv_timeout(remaining.min(Duration::from_millis(100)));
        let errors = self.errors.load(Ordering::Acquire);
        let status = match result {
            Ok(true) if errors == 0 => RecordingStatus::Complete,
            Ok(true) => RecordingStatus::Degraded,
            Err(mpsc::RecvTimeoutError::Timeout) => RecordingStatus::Timeout,
            _ => RecordingStatus::Failed,
        };
        let error = self
            .first_error
            .lock()
            .ok()
            .and_then(|held| held.clone());
        (status, error)
    }
}
impl Drop for RecordingClose {
    fn drop(&mut self) {
        self.begin_close()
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
    let first_error: super::FirstError = Arc::new(Mutex::new(None));
    let sink_first_error = first_error.clone();
    let pipe = launch(
        busy,
        budget,
        move || Files::open(&base, &name).ok(),
        move |files, rx| drain(files, rx, &sink_errors, &sink_first_error),
    )?;
    attach(id, pipe, errors, first_error, produce)
}

pub(super) fn attach(
    id: &str,
    pipe: Pipe<Unit>,
    errors: Arc<AtomicU64>,
    first_error: super::FirstError,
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
        #[cfg(any(test, feature = "test-support"))]
        fault: Mutex::new(("", false)),
        state: Mutex::new(State {
            channel: Some((pipe.sender, footer)),
            turns: VecDeque::with_capacity(9),
            ..Default::default()
        }),
        errors: errors.clone(),
        first_error: first_error.clone(),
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
        finished: pipe.finished,
        errors,
        first_error,
    };
    Some((logger, receipt))
}

#[derive(Default)]
struct Claim {
    dispatch: Option<(u64, u64)>,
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
    retired_request: Option<u64>,
    retired_execution: Option<u64>,
    pending: Option<(u64, u64, u64)>,
}
impl Turn {
    fn unfinished(&self) -> bool {
        self.pending.is_some()
            || !self.closed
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
    progress: Progress,
    finalizing: bool,
    cutoff_incomplete: bool,
    shutdown_summarized: bool,
    shutdown_summary: Option<Unit>,
}

pub(in crate::ailog) struct Producer {
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fault: Mutex<(&'static str, bool)>,
    state: Mutex<State>,
    pub(in crate::ailog) errors: Arc<AtomicU64>,
    first_error: super::FirstError,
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
    Turn(u64, bool),
    Finish(u64),
    Request(u64, u64),
    Answer(u64, u64, UsageSums),
    Execute(u64, u64, Option<(u64, u64)>),
    Attempt(u64, u64),
    Native(u64),
    End(u64, u64, u64, Option<(u64, u64)>),
    Resumed,
    Activity,
    Shutdown,
}

impl Producer {
    // Only Session can schedule a worker. Registration is evidence only.
    pub(in crate::ailog) fn scheduled(
        &self,
        turn: u64,
        registration: (u64, u64, u64),
        rollback: bool,
    ) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(t) = s.turns.iter_mut().find(|t| t.id == turn) {
            if rollback {
                if t.pending == Some(registration) {
                    t.pending = None;
                }
            } else {
                t.pending = Some(registration);
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    fn inject(&self, kind: &str, at: &str) -> Option<()> {
        let (stage, unwind) = *self.fault.lock().unwrap();
        if kind == "execution_end" && stage == at {
            assert!(!unwind, "terminal fault at {at}");
            return None;
        }
        Some(())
    }

    fn loss(&self, site: &'static str) {
        self.errors.fetch_add(1, Ordering::Relaxed);
        super::record_first_error(
            &self.first_error,
            format!("producer event loss: {site}"),
        );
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
                if s.finalizing != matches!(action, Action::Shutdown) || s.shutdown_summarized {
                    return Some(false);
                }
                let ok = s.channel.is_some() && !s.disabled && s.encoding < 2;
                if ok {
                    s.encoding += 1
                }
                ok
            };
            // A projection unwind still commits its logical claim below.
            let prepared = catch_unwind(AssertUnwindSafe(|| {
                if !encode {
                    return None;
                }
                #[cfg(any(test, feature = "test-support"))]
                self.inject(kind, "projection")?;
                let event = Event {
                    session: &self.id,
                    kind,
                    class,
                    side,
                };
                #[cfg(any(test, feature = "test-support"))]
                self.inject(kind, "snapshot")?;
                Snapshot::get(&self.secrets).and_then(|snap| {
                    #[cfg(any(test, feature = "test-support"))]
                    self.inject(kind, "encoding")?;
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
                })
            }));
            let panicked = prepared.is_err();
            let prepared = prepared.ok().flatten();
            let mut s = self.state.lock().ok()?;
            if encode {
                s.encoding -= 1
            }
            if s.disabled || s.finalizing != matches!(action, Action::Shutdown) || s.shutdown_summarized {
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
            let mut overflow = false;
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
                progress,
                ..
            } = &mut *s;
            use Action::*;
            match action {
                #[cfg(test)]
                Plain => {}
                Title(_) | Repository(_) | Resumed | Activity | Shutdown => {}
                Seed(v) => {
                    progress.shell =
                        v.pointer("/capabilities/shell").and_then(Value::as_bool) == Some(true)
                }
                Turn(id, shell) => {
                    progress.shell |= shell;
                    if watermark.is_some_and(|n| id <= n) {
                        return Some(false);
                    }
                    *watermark = Some(id);
                    if turns.len() == 9 {
                        if turns.front()?.unfinished() {
                            // Reject the new turn, retaining late terminal rights.
                            progress.advance();
                            progress.drop_event(false);
                            self.loss("turn capacity reached with unfinished turn");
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
                        pending: None,
                        retired_request: None,
                        retired_execution: None,
                    });
                    start = Some(&mut turns.back_mut()?.published);
                }
                Finish(id) => {
                    let Some(t) = turns.iter_mut().find(|t| t.id == id) else {
                        progress.advance();
                        progress.drop_event(false);
                        self.loss("finish for unknown turn");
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
                Native(id) => {
                    allowed &= turns.iter().any(|turn| turn.id == id && turn.published && !turn.closed);
                }
                Request(id, _)
                | Answer(id, ..)
                | Execute(id, ..)
                | Attempt(id, _)
                | End(id, ..) => {
                    let Some(t) = turns.iter_mut().find(|t| t.id == id) else {
                        progress.advance();
                        progress.drop_event(false);
                        self.loss("claim for unknown turn");
                        return Some(false);
                    };
                    allowed &= t.published;
                    let a = &mut t.agg;
                    match action {
                        Request(_, rid) | Execute(_, rid, _) | Attempt(_, rid) => {
                            let dispatch = if let Execute(_, _, dispatch) = action {
                                if let Some((d, q)) = dispatch {
                                    if t.pending == Some((rid, d, q)) {
                                        t.pending = None;
                                    }
                                }
                                dispatch
                            } else {
                                None
                            };
                            let (claims, retired, max) = if matches!(action, Request(..)) {
                                (&mut t.requests, &mut t.retired_request, 24)
                            } else {
                                (&mut t.executions, &mut t.retired_execution, 17)
                            };
                            if retired.is_some_and(|id| rid <= id) || claims.iter().any(|c| c.id == rid) {
                                return Some(false);
                            }
                            // IDs are issued in ascending order by Session. Retire
                            // an ended claim to keep exactly-once tracking bounded
                            // without imposing a total request or execution limit.
                            if claims.len() == max {
                                if let Some(index) = claims.iter().position(|claim| claim.ended) {
                                    let id = claims.remove(index).id;
                                    *retired = Some(retired.map_or(id, |previous| previous.max(id)));
                                } else {
                                    progress.advance();
                                    progress.drop_event(false);
                                    self.loss("claim capacity reached with no ended claim to retire");
                                    return Some(false);
                                }
                            }
                            let attempt = matches!(action, Attempt(..));
                            if !matches!(action, Request(..)) {
                                a.shell_attempts += 1;
                                a.shell_executions += u64::from(!attempt)
                            }
                            claims.push(Claim {
                                id: rid,
                                dispatch,
                                published: false,
                                ended: attempt,
                            });
                            start = Some(&mut claims.last_mut()?.published);
                        }
                        Answer(_, rid, ref usage) => {
                            let Some(claim) = t.requests.iter_mut().find(|c| c.id == rid) else {
                                if t.retired_request.is_some_and(|id| rid <= id) {
                                    return Some(false);
                                }
                                progress.advance();
                                progress.drop_event(false);
                                self.loss("answer for unknown request claim");
                                return Some(false);
                            };
                            if claim.ended {
                                return Some(false);
                            }
                            claim.ended = true;
                            allowed &= claim.published;
                            a.requests += 1;
                            totals.requests += 1;
                            let old = totals.usage.is_incomplete();
                            a.usage.absorb(usage);
                            totals.usage.absorb(usage);
                            overflow = !old && totals.usage.is_incomplete();
                        }
                        End(_, eid, duration, dispatch) => {
                            let Some(claim) = t.executions.iter_mut().find(|c| c.id == eid) else {
                                if t.retired_execution.is_some_and(|id| eid <= id) {
                                    return Some(false);
                                }
                                progress.advance();
                                progress.drop_event(false);
                                self.loss("end for unknown execution claim");
                                return Some(false);
                            };
                            if claim.ended {
                                return Some(false);
                            }
                            claim.ended = true;
                            allowed &= claim.published && claim.dispatch == dispatch;
                            a.shell_duration_ms = a.shell_duration_ms.saturating_add(duration);
                        }
                        _ => unreachable!(),
                    }
                    if t.closed && t.published && !matches!(action, Request(..)) {
                        amendment = Some((id, a.clone()))
                    }
                }
            }
            if !active {
                return Some(true);
            }
            // Only fixed-size fields remain. Lock order is state -> revision.
            if let Some((_, _, _, update)) = &prepared {
                if matches!(action, Title(_)) && update.title == metadata.title
                    || matches!(action, Repository(_)) && update.repository == metadata.repository
                {
                    return Some(true);
                }
            }
            progress.advance();
            if overflow {
                progress.lost();
                progress.details += 1;
                self.loss("usage totals overflow");
            }
            let mut sent = false;
            if let Some((revision, mut u, reduced, update)) = prepared.filter(|_| allowed) {
                let ready = if let Some(a) = aggregate {
                    u.data.truncate(u.data.len() - 2);
                    append_totals(&mut u, &a, true).is_ok()
                } else {
                    true
                };
                if ready {
                    let guard = self.secrets.inner.lock().ok()?;
                    if guard.revision == revision {
                        if reduced {
                            progress.lost();
                            if u.omitted {
                                progress.omitted += 1;
                            } else {
                                progress.details += 1;
                            }
                            self.loss("event details reduced to fit recording credits");
                        }
                        let mut next = *progress;
                        match action {
                            Request(..) => next.open_requests += 1,
                            Answer(..) => next.open_requests -= 1,
                            Execute(..) => next.open_executions += 1,
                            End(..) => next.open_executions -= 1,
                            Turn(..) => next.unfinished_turns += 1,
                            Finish(..) => next.unfinished_turns -= 1,
                            _ => {}
                        }
                        u.progress = next;
                        let tx = &channel.as_ref()?.0;
                        // A failed offer consumes the claim even on unwind. Catch
                        // inside the revision guard so neither lock is poisoned.
                        sent = catch_unwind(AssertUnwindSafe(|| {
                            #[cfg(any(test, feature = "test-support"))]
                            self.inject(kind, "submission")?;
                            tx.try_send(u).ok()
                        }))
                        .is_ok_and(|v| v.is_some());
                        if sent {
                            *progress = next;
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
                progress
                    .drop_event(!allowed && matches!(action, End(..) | Answer(..) | Finish(..)));
                progress.shutdown_losses += u64::from(matches!(action, Shutdown));
                self.loss("event not submitted (channel full or not allowed)")
            }
            if let Some((id, a)) = amendment {
                progress.advance();
                if !self.amend(&channel.as_ref()?.0, id, kind, &a, *progress) {
                    progress.drop_event(false);
                    self.loss("amendment not submitted")
                }
            }
            Some(if kind == "session_start" || matches!(action, Shutdown) {
                sent
            } else {
                !panicked
            })
        }));
        match result {
            Ok(Some(answer)) => answer,
            _ => {
                self.loss("submit panicked or state unavailable");
                self.state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .disabled = true;
                false
            }
        }
    }

    pub(in crate::ailog) fn begin_shutdown(&self) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !s.finalizing && s.channel.is_some() {
            s.finalizing = true;
            s.cutoff_incomplete = s.encoding > 0;
            s.shutdown_summary = Unit::new(&self.ledger, Class::Lifecycle, 1024);
        }
    }

    pub(in crate::ailog) fn execution_origin(&self, execution: u64, dispatch: u64) -> Option<(u64, u64)> {
        let s = self.state.lock().ok()?;
        for turn in &s.turns {
            if let Some((id, d, request)) = turn.pending {
                if id == execution && d == dispatch {
                    return Some((turn.id, request));
                }
            }
            for claim in &turn.executions {
                if let Some((d, request)) = claim.dispatch {
                    if claim.id == execution && d == dispatch {
                        return Some((turn.id, request));
                    }
                }
            }
        }
        None
    }

    pub(in crate::ailog) fn shutdown_row(&self, row: ShutdownRow<'_>) -> bool {
        self.submit("execution_shutdown", Class::Lifecycle, Action::Shutdown, None, |e, _| {
            e.field("scope", "row")?;
            e.field("token_kind", match row.custody_id {
                None => "reportless",
                Some(0) => "synthetic",
                Some(_) => "real",
            })?;
            e.field("origin_turn", row.origin.map(|(turn, _)| turn))?;
            e.field("origin_request", row.origin.map(|(_, request)| request))?;
            macro_rules! fields {
                ($($name:ident),+ $(,)?) => { $(e.field(stringify!($name), row.$name)?;)+ };
            }
            fields!(ordinal, dispatch_id, execution_id, custody_id, returned, session,
                returned_execution_id, session_execution_id, resource_execution_id,
                hold_execution_id, worker_execution_id, in_flight, attempts, age_ms,
                leader_exit_known, live_members, unreclaimed, panicked, charged, evicted,
                acquisition_unknown);
            for (name, text) in [
                ("hold_stage", row.hold_stage),
                ("worker_stage", row.worker_stage),
                ("worker_reason", row.worker_reason),
                ("phase", row.phase),
                ("owner", row.owner),
                ("operation", row.operation),
                ("last_error", row.last_error),
            ] {
                e.optional(name, text.filter(|t| t.len() <= 128))?;
            }
            if let Some(t) = row.terminal {
                e.field("terminal_execution_id", t.execution_id.0)?;
                e.field("terminal_dispatch_id", t.dispatch_id.0)?;
                e.optional("terminal_outcome", Some(t.outcome).filter(|s| s.len() <= 128))?;
                e.field("terminal_exit_code", t.exit_code)?;
                e.field("terminal_signal", t.signal)?;
                e.field("terminal_duration_ms", u64::try_from(t.duration.as_millis()).unwrap_or(u64::MAX))?;
                e.optional("terminal_cleanup", Some(t.cleanup).filter(|s| s.len() <= 128))?;
                e.optional("terminal_capture", Some(t.capture).filter(|s| s.len() <= 128))
            } else {
                e.field("terminal", ())
            }
        })
    }

    pub(in crate::ailog) fn shutdown_summary(&self, summary: ShutdownSummary) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !s.finalizing || s.channel.is_none() || s.shutdown_summarized {
            return false;
        }
        s.shutdown_summarized = true;
        let reserved = s.shutdown_summary.take();
        s.progress.advance();
        let publish = || -> Option<()> {
            let mut u = reserved.or_else(|| Unit::new(&self.ledger, Class::Lifecycle, 1024))?;
            let (pending_state, pending_count) = match summary.pending {
                ShutdownPending::Count(n) => ("count", Some(n)),
                ShutdownPending::AccountingFault => ("accounting_fault", None),
                ShutdownPending::Unknown => ("unknown", None),
            };
            u.progress = s.progress;
            header(&mut u, &self.id, "execution_shutdown").ok()?;
            write!(u, ",\"scope\":\"summary\",\"original_status\":{},\"exit_status\":3,\"decision\":", summary.original_status).ok()?;
            serde_json::to_writer(&mut u, &summary.decision).ok()?;
            write!(u, ",\"pending_state\":\"{pending_state}\",\"pending_count\":").ok()?;
            serde_json::to_writer(&mut u, &pending_count).ok()?;
            writeln!(u, ",\"uncertain\":{},\"rows_total\":{},\"rows_admitted\":{},\"rows_omitted\":{}}}",
                summary.uncertain, summary.rows_total, summary.rows_admitted,
                summary.rows_total.saturating_sub(summary.rows_admitted)).ok()?;
            u.failure = u.data.len();
            s.channel.as_ref()?.0.try_send(u).ok()
        };
        if publish().is_some() {
            return true;
        }
        s.progress.drop_event(false);
        s.progress.shutdown_losses += 1;
        self.loss("shutdown summary not submitted");
        false
    }

    fn amend(
        &self,
        tx: &SyncSender<Unit>,
        id: u64,
        kind: &str,
        a: &TurnAgg,
        progress: Progress,
    ) -> bool {
        let Some(mut u) = Unit::new(&self.ledger, Class::Lifecycle, 1024) else {
            return false;
        };
        u.progress = progress;
        header(&mut u, &self.id, "turn_amend").is_ok()
            && write!(u, ",\"turn_id\":{id},\"reason\":\"late_{kind}\"").is_ok()
            && append_totals(&mut u, a, false).is_ok()
            && tx.try_send(u).is_ok()
    }

    pub(in crate::ailog) fn seal(&self) {
        let result = catch_unwind(AssertUnwindSafe(|| -> io::Result<()> {
            let (tx, [mut health, mut end], incomplete, completed, a, mut progress) = {
                let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
                let Some((tx, footer)) = s.channel.take() else {
                    return Ok(());
                };
                drop(s.shutdown_summary.take());
                (
                    tx,
                    footer,
                    s.disabled || s.cutoff_incomplete || s.encoding > 0 || s.turns.iter().any(Turn::unfinished),
                    s.completed,
                    s.totals.clone(),
                    {
                        let mut p = s.progress;
                        for t in &s.turns {
                            p.open_requests += t
                                .requests
                                .iter()
                                .filter(|c| !c.ended && !c.published)
                                .count();
                            p.open_executions += t
                                .executions
                                .iter()
                                .filter(|c| !c.ended && !c.published)
                                .count()
                                + usize::from(t.pending.is_some());
                        }
                        p
                    },
                )
            };
            if incomplete {
                progress.advance();
                progress.lost();
                health.progress = progress;
                self.loss("unfinished recording at seal");
                header(&mut health, &self.id, "recording_health")?;
                health.write_all(b",\"unfinished\":true}\n")?;
                health.failure = health.data.len();
                if tx.try_send(health).is_err() {
                    progress.drop_event(false);
                    progress.shutdown_losses += 1;
                    self.loss("recording_health row not submitted")
                }
            }
            progress.advance();
            end.progress = progress;
            header(&mut end, &self.id, "session_end")?;
            write!(end, ",\"turns\":{completed},\"requests\":{},\"need_rounds\":{},\"usage\":{},\"log_errors\":",
                a.requests,a.need_rounds,a.usage.to_json())?;
            end.error_count = Some(end.data.len());
            writeln!(end, "{:20}}}", self.errors.load(Ordering::Acquire))?;
            end.failure = end.data.len();
            if tx.try_send(end).is_err() {
                self.loss("session_end row not submitted")
            }
            Ok(())
        }));
        if !matches!(result, Ok(Ok(()))) {
            self.loss("seal panicked or failed")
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

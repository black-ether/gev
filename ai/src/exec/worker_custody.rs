//! One waiter per execution, armed before the native worker can exist.
//! The channel carries no handle: disconnect is the one terminal instruction.
use super::*;
use std::collections::BTreeMap;
use std::sync::{mpsc, Mutex, MutexGuard, OnceLock, Weak};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetirementSummary {
    pub execution_id: ExecutionId,
    pub dispatch_id: DispatchId,
    pub outcome: &'static str,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub duration: Duration,
    pub cleanup: &'static str,
    pub capture: &'static str,
}

impl RetirementSummary {
    pub(crate) fn new(
        execution_id: ExecutionId,
        dispatch_id: DispatchId,
        result: &ExecResult,
    ) -> Self {
        Self {
            execution_id,
            dispatch_id,
            outcome: result.outcome.as_str(),
            exit_code: result.outcome.exit_code(),
            signal: result.outcome.signal(),
            duration: result.duration,
            cleanup: result.cleanup.as_str(),
            capture: result.output.capture.as_str(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CustodyFailure {
    pub execution_id: ExecutionId,
    pub dispatch_id: DispatchId,
    pub stage: &'static str,
    pub reason: &'static str,
}
struct Offered {
    handle: ExecHandle,
    result: Option<mpsc::Receiver<ExecResult>>,
}
enum Root {
    InFlight {
        _state: Weak<State>,
        executor: Option<Weak<dyn ShellExecutor>>,
    },
    Failed {
        _worker: Option<Offered>,
        _summary: Option<RetirementSummary>,
        executor: Option<Arc<dyn ShellExecutor>>,
    },
}
struct Entry(CustodyFailure, Root);
fn index() -> &'static Mutex<BTreeMap<DispatchId, Entry>> {
    static INDEX: OnceLock<Mutex<BTreeMap<DispatchId, Entry>>> = OnceLock::new();
    INDEX.get_or_init(Default::default)
}
pub fn custody_failure(id: DispatchId) -> Option<CustodyFailure> {
    lock(index()).get(&id).map(|e| e.0)
}
pub fn custody_failures() -> Vec<CustodyFailure> {
    lock(index()).values().map(|e| e.0).collect()
}
impl Root {
    fn belongs_to(&self, executor: &Arc<dyn ShellExecutor>) -> bool {
        match self {
            Root::Failed {
                executor: Some(pinned),
                ..
            } => Arc::ptr_eq(pinned, executor),
            Root::InFlight {
                executor: Some(pinned),
                ..
            } => pinned.ptr_eq(&Arc::downgrade(executor)),
            _ => false,
        }
    }
}
pub(crate) fn executor_failed(executor: &Arc<dyn ShellExecutor>) -> bool {
    lock(index())
        .values()
        .any(|entry| entry.1.belongs_to(executor))
}

/// Snapshot the last-holder index without handing the caller a worker or a
/// watch. An orphan still joining can progress. A retained root cannot.
#[derive(Debug, Clone)]
pub struct ExecutorFailure {
    pub failure: CustodyFailure,
    pub in_flight: bool,
    pub terminal: Option<RetirementSummary>,
}

pub fn executor_failures(executor: &Arc<dyn ShellExecutor>) -> Vec<ExecutorFailure> {
    lock(index())
        .values()
        .filter(|entry| entry.1.belongs_to(executor))
        .map(|Entry(failure, root)| ExecutorFailure {
            failure: *failure,
            in_flight: matches!(root, Root::InFlight { .. }),
            terminal: match root {
                Root::Failed { _summary, .. } => _summary.clone(),
                Root::InFlight { .. } => None,
            },
        })
        .collect()
}
pub(crate) fn retain_unconfirmed(
    id: ExecutionId,
    dispatch: DispatchId,
    executor: Option<Arc<dyn ShellExecutor>>,
    stage: &'static str,
    summary: Option<RetirementSummary>,
) {
    lock(index()).entry(dispatch).or_insert_with(|| {
        Entry(
            CustodyFailure {
                execution_id: id,
                dispatch_id: dispatch,
                stage,
                reason: "cleanup has no confirmed owner",
            },
            Root::Failed {
                _worker: None,
                _summary: summary,
                executor,
            },
        )
    });
}
pub(crate) struct PollObligation {
    pub id: ExecutionId,
    pub dispatch: DispatchId,
    pub executor: Option<Arc<dyn ShellExecutor>>,
    pub summary: Option<RetirementSummary>,
}
impl Drop for PollObligation {
    fn drop(&mut self) {
        if std::thread::panicking() {
            retain_unconfirmed(
                self.id,
                self.dispatch,
                self.executor.take(),
                "result processing",
                self.summary.take(),
            );
        }
    }
}

enum Phase {
    Empty,
    WaiterLost,
    Offered(Offered),
    Joining,
    Done,
    Retained,
}
#[derive(Clone, Copy)]
enum Proof {
    Unknown,
    Token(CustodyId, bool), // true only after observing a matching registry row
    Settled,
}
struct Slot {
    phase: Phase,
    proof: Proof,
    orphan: bool,
    terminal: Option<RetirementSummary>,
    abandoned: Option<CustodyReport>,
}
struct State {
    slot: Mutex<Slot>,
    // Serializes registry observations/acknowledgements, not transfer or drop.
    refresh: Mutex<()>,
    id: ExecutionId,
    dispatch: DispatchId,
    executor: Option<Arc<dyn ShellExecutor>>,
    started: Instant,
    #[cfg(test)]
    hooks: Hooks,
}
impl State {
    fn new(
        id: ExecutionId,
        dispatch: DispatchId,
        executor: Option<Arc<dyn ShellExecutor>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            dispatch,
            executor,
            started: Instant::now(),
            refresh: Mutex::new(()),
            slot: Mutex::new(Slot {
                phase: Phase::Empty,
                proof: Proof::Unknown,
                orphan: false,
                terminal: None,
                abandoned: None,
            }),
            #[cfg(test)]
            hooks: Hooks::default(),
        })
    }
    fn info(&self, stage: &'static str, reason: &'static str) -> CustodyFailure {
        CustodyFailure {
            execution_id: self.id,
            dispatch_id: self.dispatch,
            stage,
            reason,
        }
    }
    // Caller holds slot. Index is always the leaf lock. No backend calls here.
    fn retain(&self, slot: &mut Slot, work: Option<Offered>, stage: &'static str) {
        lock(index()).insert(
            self.dispatch,
            Entry(
                self.info(stage, "worker retirement unconfirmed"),
                Root::Failed {
                    _worker: work,
                    _summary: slot.terminal.clone(),
                    executor: self.executor.clone(),
                },
            ),
        );
        slot.phase = Phase::Retained;
    }
    fn classify(self: &Arc<Self>, s: &mut Slot) {
        if !s.orphan {
            return;
        }
        match s.phase {
            Phase::Done => match s.proof {
                Proof::Settled | Proof::Token(_, true) => {
                    lock(index()).remove(&self.dispatch);
                }
                _ => self.retain(s, None, "unobserved terminal"),
            },
            Phase::Offered(_) | Phase::Joining => {
                lock(index()).insert(
                    self.dispatch,
                    Entry(
                        self.info("in flight", "last observer retired"),
                        Root::InFlight {
                            _state: Arc::downgrade(self),
                            executor: self.executor.as_ref().map(Arc::downgrade),
                        },
                    ),
                );
            }
            _ => (),
        }
    }
    fn lookup(&self, token: Option<CustodyId>) -> Option<CustodyReport> {
        let e = self.executor.as_ref()?;
        match token {
            Some(id) => e.custody_status(id).filter(|r| r.custody_id == id),
            None => recover_dispatch_custody(e, self.id, self.dispatch),
        }
        .filter(|r| r.dispatch_id == self.dispatch && r.execution_id == self.id)
    }
    fn observe(&self, token: Option<CustodyId>, clean: bool) -> Proof {
        if let Some(row) = self.lookup(token) {
            if row.phase.releases_barrier() {
                self.executor
                    .as_ref()
                    .unwrap()
                    .acknowledge_custody(row.custody_id);
                Proof::Settled
            } else {
                Proof::Token(row.custody_id, true)
            }
        } else if let Some(id) = token {
            Proof::Token(id, false)
        } else if clean {
            Proof::Settled
        } else {
            Proof::Unknown
        }
    }
}

pub(crate) struct WaiterTicket {
    // Never cloned; never stored inside State or the worker. Drop wakes waiter,
    // even during unwind between publishing the offer and returning its watch.
    _wake: mpsc::Sender<()>,
    state: Arc<State>,
}
impl WaiterTicket {
    pub(crate) fn arm(
        id: ExecutionId,
        dispatch: DispatchId,
        executor: Arc<dyn ShellExecutor>,
        #[cfg(test)] exit: Option<mpsc::Sender<()>>,
    ) -> std::io::Result<Self> {
        let state = State::new(id, dispatch, Some(executor));
        #[cfg(test)]
        {
            *lock(&state.hooks.exit) = exit;
        }
        Self::launch(state)
    }
    fn launch(state: Arc<State>) -> std::io::Result<Self> {
        let (wake, wait) = mpsc::channel();
        let owned = state.clone();
        std::thread::Builder::new()
            .name("gev-custody".into())
            .spawn(move || run_waiter(owned, wait))?;
        Ok(Self { _wake: wake, state })
    }
    pub(crate) fn offer(
        self,
        handle: ExecHandle,
        result: Option<mpsc::Receiver<ExecResult>>,
    ) -> CustodyWatch {
        let watch = CustodyWatch(Arc::new(Observer(self.state.clone())));
        let mut offer = OfferGuard {
            ticket: self,
            work: Some(Offered { handle, result }),
        };
        #[cfg(test)]
        offer.ticket.state.hooks.at("before publish");
        offer.publish();
        #[cfg(test)]
        offer.ticket.state.hooks.at("after publish");
        watch
    }
}

/// If the offering thread unwinds, offer the handle before the sender's
/// destructor wakes the waiter, with the returned watch still alive.
struct OfferGuard {
    ticket: WaiterTicket,
    work: Option<Offered>,
}
impl OfferGuard {
    fn publish(&mut self) {
        let Some(work) = self.work.take() else { return };
        let state = &self.ticket.state;
        let mut s = lock(&state.slot);
        if matches!(s.phase, Phase::WaiterLost) {
            state.retain(&mut s, Some(work), "before offer");
        } else {
            s.phase = Phase::Offered(work);
            state.classify(&mut s);
        }
    }
}
impl Drop for OfferGuard {
    fn drop(&mut self) {
        self.publish();
    }
}

// Also covers caller-created handles: Builder never owns the only handle.
pub fn spawn_custody_joiner(handle: ExecHandle) -> CustodyWatch {
    let state = State::new(
        handle.execution_id,
        handle.dispatch_id,
        handle.executor.clone(),
    );
    let ticket = WaiterTicket::launch(state.clone());
    offer_or_retain(state, handle, ticket)
}

fn offer_or_retain(
    state: Arc<State>,
    handle: ExecHandle,
    ticket: std::io::Result<WaiterTicket>,
) -> CustodyWatch {
    match ticket {
        Ok(ticket) => ticket.offer(handle, None),
        Err(_) => {
            state.retain(
                &mut lock(&state.slot),
                Some(Offered {
                    handle,
                    result: None,
                }),
                "waiter launch",
            );
            CustodyWatch(Arc::new(Observer(state)))
        }
    }
}

struct Claim {
    state: Arc<State>,
    work: Option<Offered>,
}
impl Drop for Claim {
    fn drop(&mut self) {
        let mut s = lock(&self.state.slot);
        match std::mem::replace(&mut s.phase, Phase::WaiterLost) {
            Phase::Offered(work) => self.state.retain(&mut s, Some(work), "before claim"),
            Phase::Joining => self.state.retain(&mut s, self.work.take(), "joining"),
            Phase::Empty => (),
            other => s.phase = other,
        }
    }
}
pub(crate) fn join_result(
    worker: std::thread::JoinHandle<ExecResult>,
    id: ExecutionId,
    rx: Option<mpsc::Receiver<ExecResult>>,
) -> ExecResult {
    match worker.join() {
        Ok(result) => result,
        Err(_) => {
            let failed = CleanupStatus::Failed(CleanupFailure::unattempted(
                "execution worker terminated unexpectedly",
            ));
            let mut result = rx.and_then(|r| r.try_recv().ok()).unwrap_or_else(|| {
                parked_result(
                    id,
                    ExecOutcome::Uncertain("execution worker panicked".into()),
                    failed.clone(),
                )
            });
            result.cleanup = failed;
            result
        }
    }
}

fn run_waiter(state: Arc<State>, wait: mpsc::Receiver<()>) {
    #[cfg(test)]
    let _exit = ExitAck(lock(&state.hooks.exit).take());
    let state = state; // state releases before the exit acknowledgement
    let mut claim = Claim {
        state: state.clone(),
        work: None,
    };
    #[cfg(test)]
    state.hooks.at("entry");
    let _ = wait.recv();
    #[cfg(test)]
    state.hooks.at("offer");
    {
        let mut s = lock(&state.slot);
        if !matches!(s.phase, Phase::Offered(_)) {
            return;
        }
        if let Phase::Offered(work) = std::mem::replace(&mut s.phase, Phase::Joining) {
            claim.work = Some(work);
        }
    }
    #[cfg(test)]
    state.hooks.at("claim");
    #[cfg(test)]
    state.hooks.joins.fetch_add(1, Ordering::SeqCst);
    let Offered { handle, result: rx } = claim.work.take().unwrap();
    let mut result = join_result(handle.worker, state.id, rx);
    lock(&state.slot).terminal = Some(RetirementSummary::new(state.id, state.dispatch, &result));
    #[cfg(test)]
    state.hooks.at("joined");
    let proof = state.observe(result.custody_id, result.cleanup == CleanupStatus::Complete);
    // No slot or registry lock across optional evidence. Publication below
    // is unconditional and uses only the original summary and proof.
    terminal::finish(
        &mut result,
        handle.context.as_ref(),
        state.id,
        state.dispatch,
        handle.timeout_clamped,
        handle.output_limits,
        handle.redaction_revision,
        handle.logger.as_deref(),
        handle.turn_id,
    );
    #[cfg(test)]
    state.hooks.at("publication");
    let mut s = lock(&state.slot);
    s.proof = proof;
    #[cfg(test)]
    state.hooks.publications.fetch_add(1, Ordering::SeqCst);
    s.phase = Phase::Done;
    state.classify(&mut s);
}

struct Observer(Arc<State>);
impl Drop for Observer {
    fn drop(&mut self) {
        let mut s = lock(&self.0.slot);
        s.orphan = true;
        self.0.classify(&mut s);
    }
}
#[derive(Clone)]
pub struct CustodyWatch(Arc<Observer>);
impl CustodyWatch {
    fn state(&self) -> &State {
        &self.0 .0
    }
    pub fn executor(&self) -> Option<Arc<dyn ShellExecutor>> {
        (!matches!(lock(&self.state().slot).proof, Proof::Settled))
            .then(|| self.state().executor.clone())
            .flatten()
    }
    pub fn summary(&self) -> Option<RetirementSummary> {
        let s = lock(&self.state().slot);
        if matches!(s.phase, Phase::Done | Phase::Retained) {
            s.terminal.clone()
        } else {
            None
        }
    }
    pub(crate) fn status(&self) -> (bool, Option<CustodyId>) {
        let s = lock(&self.state().slot);
        (
            matches!(s.phase, Phase::Done | Phase::Retained),
            match s.proof {
                Proof::Token(id, _) => Some(id),
                _ => None,
            },
        )
    }
    pub fn outstanding(&self) -> bool {
        let state = self.state();
        let _refresh = lock(&state.refresh);
        let token = {
            let s = lock(&state.slot);
            if !matches!(s.phase, Phase::Done) {
                return true;
            }
            match s.proof {
                Proof::Settled => return false,
                Proof::Token(id, _) => Some(id),
                Proof::Unknown => None,
            }
        };
        let proof = state.observe(token, false);
        lock(&state.slot).proof = proof;
        !matches!(proof, Proof::Settled)
    }
    fn unknown(&self, phase: CustodyPhase) -> CustodyReport {
        let state = self.state();
        unconfirmed_custody_report(state.id, state.dispatch, state.started, phase, "custody could not be confirmed: absence of an entry does not prove absence of a process".into())
    }
    pub fn custody_report(&self) -> Option<CustodyReport> {
        let state = self.state();
        let s = lock(&state.slot);
        if let Some(row) = &s.abandoned {
            return Some(row.clone());
        }
        let token = match s.proof {
            Proof::Settled => return None,
            Proof::Token(id, _) => Some(id),
            _ => None,
        };
        let terminal = matches!(s.phase, Phase::Done | Phase::Retained);
        drop(s);
        state
            .lookup(token)
            .or_else(|| terminal.then(|| self.unknown(CustodyPhase::Failed)))
    }
    pub fn abandon_custody(&self) -> Option<CustodyReport> {
        let state = self.state();
        let _refresh = lock(&state.refresh);
        let s = lock(&state.slot);
        if s.abandoned.is_some() {
            return s.abandoned.clone();
        }
        if matches!(s.phase, Phase::Retained) {
            return None; // a failed handoff is a process-lifetime hold
        }
        let joined = matches!(s.phase, Phase::Done);
        let token = match s.proof {
            Proof::Settled => return None,
            Proof::Token(id, _) => Some(id),
            _ => None,
        };
        drop(s);
        if let Some(row) = state.lookup(token) {
            if joined {
                lock(&state.slot).proof = Proof::Token(row.custody_id, true);
            }
            let executor = state.executor.as_ref()?;
            let reply = abandon_matching(executor, &row)?;
            if joined && reply.phase.releases_barrier() {
                executor.acknowledge_custody(row.custody_id);
                lock(&state.slot).proof = Proof::Settled;
            }
            return Some(reply);
        }
        if !joined || token.is_some() {
            return None;
        }
        let row = self.unknown(CustodyPhase::Abandoned);
        let mut s = lock(&state.slot);
        s.abandoned = Some(row.clone());
        s.proof = Proof::Settled;
        Some(row)
    }
}

#[cfg(test)]
#[derive(Default)]
struct Hooks {
    joins: std::sync::atomic::AtomicUsize,
    publications: std::sync::atomic::AtomicUsize,
    gate: Mutex<Option<(&'static str, mpsc::Sender<()>, mpsc::Receiver<bool>)>>,
    exit: Mutex<Option<mpsc::Sender<()>>>,
}
#[cfg(test)]
impl Hooks {
    fn at(&self, stage: &str) {
        let mut guard = lock(&self.gate);
        if guard.as_ref().is_some_and(|g| g.0 == stage) {
            let (_, entered, release) = guard.take().unwrap();
            drop(guard);
            entered.send(()).unwrap();
            assert!(
                release.recv_timeout(Duration::from_secs(5)).unwrap(),
                "injected waiter failure"
            );
        }
    }
}
#[cfg(test)]
mod tests;
#[cfg(test)]
struct ExitAck(Option<mpsc::Sender<()>>);
#[cfg(test)]
impl Drop for ExitAck {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

#[cfg(test)]
impl WaiterTicket {
    pub(crate) fn proof_probe(&self) -> impl Fn() -> (usize, usize) {
        let state = self.state.clone();
        move || {
            (
                state.hooks.joins.load(Ordering::SeqCst),
                state.hooks.publications.load(Ordering::SeqCst),
            )
        }
    }

    pub(crate) fn pause(&self, at: &'static str) -> (mpsc::Receiver<()>, mpsc::Sender<bool>) {
        let (entered, wait) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        *lock(&self.state.hooks.gate) = Some((at, entered, gate));
        (wait, resume)
    }
}

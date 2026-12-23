use super::*;

#[derive(Clone, Debug)]
pub(super) enum Scripted {
    Reclaimed {
        historical_error: Option<String>,
    },
    Unresolved {
        live_members: Option<usize>,
        last_error: Option<String>,
    },
    Lost {
        residual: bool,
        leader_exit_known: bool,
        live_members: Option<usize>,
        last_error: Option<String>,
    },
    Quarantined {
        residual: bool,
        leader_exit_known: bool,
        live_members: Option<usize>,
        last_error: Option<String>,
    },
    /// Models settling an independent process component once; the
    /// lease still retains a pending reader.
    SettleProcess {
        leader_exit_known: bool,
    },
    /// Models settling the independent reader component, completing
    /// the lease without repeating process cleanup.
    SettleReader {
        historical_error: Option<String>,
    },
    Panic,
}

pub(super) struct AttemptGate {
    entered: (Mutex<bool>, Condvar),
    release: (Mutex<bool>, Condvar),
}

pub(super) struct AttemptGateHandle {
    gate: Arc<AttemptGate>,
}

impl AttemptGateHandle {
    pub(super) fn wait_entered(&self, timeout: Duration) -> bool {
        let (mutex, condvar) = &self.gate.entered;
        let deadline = Instant::now() + timeout;
        let mut entered = mutex.lock().unwrap();
        while !*entered {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (guard, _) = condvar
                .wait_timeout(entered, deadline - now)
                .unwrap();
            entered = guard;
        }
        true
    }

    pub(super) fn release(&self) {
        let (mutex, condvar) = &self.gate.release;
        let mut released = mutex.lock().unwrap();
        *released = true;
        condvar.notify_all();
    }
}

pub(super) struct LeaseState {
    reaped: bool,
    ownership_lost: bool,
    residual: bool,
    leader_exit_known: bool,
    historical_error: Option<String>,
    disarmed: bool,
    process_cleaned: bool,
    reader_cleaned: bool,
}

pub(super) struct FakeLease {
    id: u64,
    state: Arc<Mutex<LeaseState>>,
    backend: FakeBackend,
}

impl FakeLease {
    pub(super) fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for FakeLease {
    fn drop(&mut self) {
        let disarmed = self.state.lock().unwrap().disarmed;
        self.backend
            .inner
            .drops
            .fetch_add(1, Ordering::SeqCst);
        if !disarmed {
            self.backend
                .inner
                .undisarmed_drops
                .fetch_add(1, Ordering::SeqCst);
        }
    }
}

pub(super) struct FakeInner {
    next_id: AtomicU64,
    scripts: Mutex<HashMap<u64, VecDeque<Scripted>>>,
    attempts: Mutex<Vec<(u64, Duration)>>,
    process_cleanups: Mutex<Vec<u64>>,
    reader_cleanups: Mutex<Vec<u64>>,
    gates: Mutex<HashMap<u64, Arc<AttemptGate>>>,
    observe_gates: Mutex<HashMap<u64, Arc<AttemptGate>>>,
    disarm_gates: Mutex<HashMap<u64, Arc<AttemptGate>>>,
    released_reclaimed: Mutex<Vec<u64>>,
    released_lost: Mutex<Vec<u64>>,
    disposed_abandoned: Mutex<Vec<u64>>,
    observe_calls: Mutex<Vec<u64>>,
    disarm_calls: Mutex<Vec<u64>>,
    release_reclaimed_calls: Mutex<Vec<u64>>,
    release_lost_calls: Mutex<Vec<u64>>,
    dispose_calls: Mutex<Vec<u64>>,
    panic_observe: Mutex<HashMap<u64, usize>>,
    panic_disarm: Mutex<HashMap<u64, usize>>,
    panic_release_reclaimed: Mutex<HashMap<u64, usize>>,
    panic_release_lost: Mutex<HashMap<u64, usize>>,
    panic_dispose: Mutex<HashMap<u64, usize>>,
    drops: AtomicUsize,
    undisarmed_drops: AtomicUsize,
}

#[derive(Clone)]
pub(super) struct FakeBackend {
    inner: Arc<FakeInner>,
}

impl FakeBackend {
    pub(super) fn new() -> FakeBackend {
        FakeBackend {
            inner: Arc::new(FakeInner {
                next_id: AtomicU64::new(1),
                scripts: Mutex::new(HashMap::new()),
                attempts: Mutex::new(Vec::new()),
                process_cleanups: Mutex::new(Vec::new()),
                reader_cleanups: Mutex::new(Vec::new()),
                gates: Mutex::new(HashMap::new()),
                observe_gates: Mutex::new(HashMap::new()),
                disarm_gates: Mutex::new(HashMap::new()),
                released_reclaimed: Mutex::new(Vec::new()),
                released_lost: Mutex::new(Vec::new()),
                disposed_abandoned: Mutex::new(Vec::new()),
                observe_calls: Mutex::new(Vec::new()),
                disarm_calls: Mutex::new(Vec::new()),
                release_reclaimed_calls: Mutex::new(Vec::new()),
                release_lost_calls: Mutex::new(Vec::new()),
                dispose_calls: Mutex::new(Vec::new()),
                panic_observe: Mutex::new(HashMap::new()),
                panic_disarm: Mutex::new(HashMap::new()),
                panic_release_reclaimed: Mutex::new(HashMap::new()),
                panic_release_lost: Mutex::new(HashMap::new()),
                panic_dispose: Mutex::new(HashMap::new()),
                drops: AtomicUsize::new(0),
                undisarmed_drops: AtomicUsize::new(0),
            }),
        }
    }

    pub(super) fn should_panic(map: &Mutex<HashMap<u64, usize>>, id: u64) -> bool {
        let mut map = map.lock().unwrap();
        if let Some(remaining) = map.get_mut(&id) {
            if *remaining == usize::MAX {
                return true;
            }
            if *remaining > 0 {
                *remaining -= 1;
                return true;
            }
        }
        false
    }

    pub(super) fn panic_observe(&self, id: u64, times: usize) {
        self.inner.panic_observe.lock().unwrap().insert(id, times);
    }

    pub(super) fn panic_disarm(&self, id: u64, times: usize) {
        self.inner.panic_disarm.lock().unwrap().insert(id, times);
    }

    pub(super) fn panic_release_reclaimed(&self, id: u64, times: usize) {
        self.inner
            .panic_release_reclaimed
            .lock()
            .unwrap()
            .insert(id, times);
    }

    pub(super) fn panic_release_lost(&self, id: u64, times: usize) {
        self.inner
            .panic_release_lost
            .lock()
            .unwrap()
            .insert(id, times);
    }

    pub(super) fn panic_dispose(&self, id: u64, times: usize) {
        self.inner.panic_dispose.lock().unwrap().insert(id, times);
    }

    pub(super) fn hook_calls(slot: &Mutex<Vec<u64>>) -> usize {
        slot.lock().unwrap().len()
    }

    pub(super) fn new_lease_with(
        &self,
        reaped: bool,
        ownership_lost: bool,
        residual: bool,
        leader_exit_known: bool,
        historical_error: Option<String>,
    ) -> FakeLease {
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        FakeLease {
            id,
            state: Arc::new(Mutex::new(LeaseState {
                reaped,
                ownership_lost,
                residual,
                leader_exit_known,
                historical_error,
                disarmed: false,
                process_cleaned: false,
                reader_cleaned: false,
            })),
            backend: self.clone(),
        }
    }

    pub(super) fn new_residual_lease(&self) -> FakeLease {
        self.new_lease_with(false, false, true, true, None)
    }

    pub(super) fn new_reclaimed_lease(&self, historical_error: Option<String>) -> FakeLease {
        self.new_lease_with(true, false, false, true, historical_error)
    }

    pub(super) fn script(&self, id: u64, steps: Vec<Scripted>) {
        self.inner
            .scripts
            .lock()
            .unwrap()
            .insert(id, steps.into_iter().collect());
    }

    pub(super) fn gate_attempt(&self, id: u64) -> AttemptGateHandle {
        let gate = Arc::new(AttemptGate {
            entered: (Mutex::new(false), Condvar::new()),
            release: (Mutex::new(false), Condvar::new()),
        });
        self.inner.gates.lock().unwrap().insert(id, gate.clone());
        AttemptGateHandle { gate }
    }

    pub(super) fn gate_observe(&self, id: u64) -> AttemptGateHandle {
        let gate = Arc::new(AttemptGate {
            entered: (Mutex::new(false), Condvar::new()),
            release: (Mutex::new(false), Condvar::new()),
        });
        self.inner
            .observe_gates
            .lock()
            .unwrap()
            .insert(id, gate.clone());
        AttemptGateHandle { gate }
    }

    pub(super) fn gate_disarm(&self, id: u64) -> AttemptGateHandle {
        let gate = Arc::new(AttemptGate {
            entered: (Mutex::new(false), Condvar::new()),
            release: (Mutex::new(false), Condvar::new()),
        });
        self.inner
            .disarm_gates
            .lock()
            .unwrap()
            .insert(id, gate.clone());
        AttemptGateHandle { gate }
    }

    pub(super) fn attempt_ids(&self) -> Vec<u64> {
        self.inner
            .attempts
            .lock()
            .unwrap()
            .iter()
            .map(|(id, _)| *id)
            .collect()
    }

    pub(super) fn attempts_len(&self) -> usize {
        self.inner.attempts.lock().unwrap().len()
    }

    pub(super) fn attempt_budgets(&self) -> Vec<Duration> {
        self.inner
            .attempts
            .lock()
            .unwrap()
            .iter()
            .map(|(_, budget)| *budget)
            .collect()
    }

    pub(super) fn released_reclaimed(&self) -> Vec<u64> {
        self.inner.released_reclaimed.lock().unwrap().clone()
    }

    pub(super) fn released_lost(&self) -> Vec<u64> {
        self.inner.released_lost.lock().unwrap().clone()
    }

    pub(super) fn disposed_abandoned(&self) -> Vec<u64> {
        self.inner.disposed_abandoned.lock().unwrap().clone()
    }

    pub(super) fn undisarmed_drops(&self) -> usize {
        self.inner.undisarmed_drops.load(Ordering::SeqCst)
    }

    pub(super) fn drops(&self) -> usize {
        self.inner.drops.load(Ordering::SeqCst)
    }

    pub(super) fn observe_calls(&self) -> usize {
        Self::hook_calls(&self.inner.observe_calls)
    }

    pub(super) fn disarm_calls(&self) -> usize {
        Self::hook_calls(&self.inner.disarm_calls)
    }

    pub(super) fn release_reclaimed_calls(&self) -> usize {
        Self::hook_calls(&self.inner.release_reclaimed_calls)
    }

    pub(super) fn release_lost_calls(&self) -> usize {
        Self::hook_calls(&self.inner.release_lost_calls)
    }

    pub(super) fn dispose_calls(&self) -> usize {
        Self::hook_calls(&self.inner.dispose_calls)
    }

    pub(super) fn process_cleanups(&self) -> Vec<u64> {
        self.inner.process_cleanups.lock().unwrap().clone()
    }

    pub(super) fn reader_cleanups(&self) -> Vec<u64> {
        self.inner.reader_cleanups.lock().unwrap().clone()
    }
}

impl CustodyBackend for FakeBackend {
    type Lease = FakeLease;

    fn attempt(&self, lease: &mut FakeLease, budget: Duration) -> BackendAttempt {
        let gate = self.inner.gates.lock().unwrap().remove(&lease.id);
        if let Some(gate) = gate {
            {
                let (mutex, condvar) = &gate.entered;
                let mut entered = mutex.lock().unwrap();
                *entered = true;
                condvar.notify_all();
            }
            {
                let (mutex, condvar) = &gate.release;
                let mut released = mutex.lock().unwrap();
                while !*released {
                    released = condvar.wait(released).unwrap();
                }
            }
        }
        self.inner
            .attempts
            .lock()
            .unwrap()
            .push((lease.id, budget));
        let step = self
            .inner
            .scripts
            .lock()
            .unwrap()
            .get_mut(&lease.id)
            .and_then(|steps| steps.pop_front())
            .unwrap_or_else(|| Scripted::Unresolved {
                live_members: None,
                last_error: Some("still unresolved".to_string()),
            });
        match step {
            Scripted::Reclaimed { historical_error } => {
                {
                    let mut state = lease.state.lock().unwrap();
                    state.reaped = true;
                    state.residual = false;
                    state.historical_error = historical_error.clone();
                }
                BackendAttempt {
                    disposition: BackendDisposition::Reclaimed,
                    leader_exit_known: true,
                    live_members: Some(0),
                    last_error: None,
                    historical_error,
                    residual_ownership: false,
                }
            }
            Scripted::Unresolved {
                live_members,
                last_error,
            } => {
                let leader_exit_known = {
                    let mut state = lease.state.lock().unwrap();
                    state.residual = true;
                    state.leader_exit_known
                };
                BackendAttempt {
                    disposition: BackendDisposition::Unresolved,
                    leader_exit_known,
                    live_members,
                    last_error,
                    historical_error: None,
                    residual_ownership: true,
                }
            }
            Scripted::Lost {
                residual,
                leader_exit_known,
                live_members,
                last_error,
            } => {
                {
                    let mut state = lease.state.lock().unwrap();
                    state.ownership_lost = true;
                    state.residual = residual;
                    state.leader_exit_known = leader_exit_known;
                }
                BackendAttempt {
                    disposition: BackendDisposition::OwnershipLost,
                    leader_exit_known,
                    live_members,
                    last_error,
                    historical_error: None,
                    residual_ownership: residual,
                }
            }
            Scripted::Quarantined {
                residual,
                leader_exit_known,
                live_members,
                last_error,
            } => {
                {
                    let mut state = lease.state.lock().unwrap();
                    state.residual = residual;
                    state.leader_exit_known = leader_exit_known;
                }
                BackendAttempt {
                    disposition: BackendDisposition::Quarantined,
                    leader_exit_known,
                    live_members,
                    last_error,
                    historical_error: None,
                    residual_ownership: residual,
                }
            }
            Scripted::SettleProcess { leader_exit_known } => {
                {
                    let mut state = lease.state.lock().unwrap();
                    if !state.process_cleaned {
                        self.inner.process_cleanups.lock().unwrap().push(lease.id);
                        state.process_cleaned = true;
                    }
                    state.residual = true;
                    state.leader_exit_known = leader_exit_known;
                }
                BackendAttempt {
                    disposition: BackendDisposition::Unresolved,
                    leader_exit_known,
                    live_members: Some(0),
                    last_error: Some("process settled; reader unresolved".to_string()),
                    historical_error: None,
                    residual_ownership: true,
                }
            }
            Scripted::SettleReader { historical_error } => {
                {
                    let mut state = lease.state.lock().unwrap();
                    if !state.reader_cleaned {
                        self.inner.reader_cleanups.lock().unwrap().push(lease.id);
                        state.reader_cleaned = true;
                    }
                    state.reaped = true;
                    state.residual = false;
                    state.historical_error = historical_error.clone();
                }
                BackendAttempt {
                    disposition: BackendDisposition::Reclaimed,
                    leader_exit_known: true,
                    live_members: Some(0),
                    last_error: None,
                    historical_error,
                    residual_ownership: false,
                }
            }
            Scripted::Panic => panic!("scripted backend attempt panic"),
        }
    }

    fn observe(&self, lease: &FakeLease) -> BackendObservation {
        self.inner.observe_calls.lock().unwrap().push(lease.id);
        let gate = self.inner.observe_gates.lock().unwrap().remove(&lease.id);
        if let Some(gate) = gate {
            {
                let (mutex, condvar) = &gate.entered;
                let mut entered = mutex.lock().unwrap();
                *entered = true;
                condvar.notify_all();
            }
            {
                let (mutex, condvar) = &gate.release;
                let mut released = mutex.lock().unwrap();
                while !*released {
                    released = condvar.wait(released).unwrap();
                }
            }
        }
        if Self::should_panic(&self.inner.panic_observe, lease.id) {
            panic!("test backend observe panicked for lease {}", lease.id);
        }
        let state = lease.state.lock().unwrap();
        if state.reaped {
            BackendObservation::reclaimed(state.historical_error.clone())
        } else if state.ownership_lost {
            BackendObservation::ownership_lost(state.leader_exit_known, state.residual)
        } else {
            BackendObservation::residual(state.leader_exit_known)
        }
    }

    fn disarm_drop(&self, lease: &mut FakeLease) {
        let gate = self.inner.disarm_gates.lock().unwrap().remove(&lease.id);
        if let Some(gate) = gate {
            {
                let (mutex, condvar) = &gate.entered;
                let mut entered = mutex.lock().unwrap();
                *entered = true;
                condvar.notify_all();
            }
            {
                let (mutex, condvar) = &gate.release;
                let mut released = mutex.lock().unwrap();
                while !*released {
                    released = condvar.wait(released).unwrap();
                }
            }
        }
        self.inner.disarm_calls.lock().unwrap().push(lease.id);
        if Self::should_panic(&self.inner.panic_disarm, lease.id) {
            panic!("test backend disarm_drop panicked for lease {}", lease.id);
        }
        lease.state.lock().unwrap().disarmed = true;
    }

    fn release_reclaimed(&self, lease: &mut FakeLease) {
        self.inner
            .release_reclaimed_calls
            .lock()
            .unwrap()
            .push(lease.id);
        if Self::should_panic(&self.inner.panic_release_reclaimed, lease.id) {
            panic!(
                "test backend release_reclaimed panicked for lease {}",
                lease.id
            );
        }
        {
            let mut state = lease.state.lock().unwrap();
            assert!(state.reaped, "release_reclaimed requires confirmed reclamation");
            assert!(!state.residual, "release_reclaimed requires no residual ownership");
            state.disarmed = true;
        }
        self.inner.released_reclaimed.lock().unwrap().push(lease.id);
    }

    fn release_ownership_lost(&self, lease: &mut FakeLease) {
        self.inner
            .release_lost_calls
            .lock()
            .unwrap()
            .push(lease.id);
        if Self::should_panic(&self.inner.panic_release_lost, lease.id) {
            panic!(
                "test backend release_ownership_lost panicked for lease {}",
                lease.id
            );
        }
        {
            let mut state = lease.state.lock().unwrap();
            assert!(state.ownership_lost, "release_ownership_lost requires lost ownership");
            assert!(!state.residual, "release_ownership_lost requires no residual ownership");
            state.disarmed = true;
        }
        self.inner.released_lost.lock().unwrap().push(lease.id);
    }

    fn dispose_abandoned(&self, lease: &mut FakeLease) {
        self.inner
            .dispose_calls
            .lock()
            .unwrap()
            .push(lease.id);
        if Self::should_panic(&self.inner.panic_dispose, lease.id) {
            panic!("test backend dispose_abandoned panicked for lease {}", lease.id);
        }
        lease.state.lock().unwrap().disarmed = true;
        self.inner.disposed_abandoned.lock().unwrap().push(lease.id);
    }
}

pub(super) fn reserve(
    registry: &CustodyRegistry<FakeBackend>,
    dispatch: u64,
) -> CustodyReservation<FakeBackend> {
    registry
        .reserve(DispatchId(dispatch), ExecutionId(dispatch), ExecControl::new())
        .expect("reservation succeeds")
}

pub(super) fn settle_inline_reclaimed(
    registry: &CustodyRegistry<FakeBackend>,
    backend: &FakeBackend,
    dispatch: u64,
) -> CustodyId {
    let lease = backend.new_reclaimed_lease(None);
    let reservation = reserve(registry, dispatch);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(reservation.settle(lease, None, None), None);
    id
}

pub(super) fn settle_residual_entry(
    registry: &CustodyRegistry<FakeBackend>,
    backend: &FakeBackend,
    dispatch: u64,
    steps: Vec<Scripted>,
) -> (CustodyId, u64) {
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    backend.script(lease_id, steps);
    let reservation = reserve(registry, dispatch);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(reservation.settle(lease, None, None), Some(id));
    (id, lease_id)
}

pub(super) fn assert_same_evidence(left: &CustodyReport, right: &CustodyReport) {
    assert_eq!(left.custody_id, right.custody_id);
    assert_eq!(left.execution_id, right.execution_id);
    assert_eq!(left.dispatch_id, right.dispatch_id);
    assert_eq!(left.phase, right.phase);
    assert_eq!(left.leader_exit_known, right.leader_exit_known);
    assert_eq!(left.live_members, right.live_members);
    assert_eq!(left.attempts, right.attempts);
    assert_eq!(left.last_error, right.last_error);
    assert_eq!(left.resources_not_reclaimed, right.resources_not_reclaimed);
}

pub(super) fn break_reclaimer_transfer(registry: &CustodyRegistry<FakeBackend>) {
    let (tx, rx) = std::sync::mpsc::channel::<ReclaimMsg<FakeBackend>>();
    drop(rx);
    let old_tx = {
        let mut slot = registry.inner.reclaimer_tx.lock().unwrap();
        slot.replace(tx)
    };
    drop(old_tx);
    if let Some(handle) = registry.inner.reclaimer_join.lock().unwrap().take() {
        handle.join().expect("old reclaimer exits after sender drop");
    }
}

pub(super) fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if predicate() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub(super) fn wait_phase(
    registry: &CustodyRegistry<FakeBackend>,
    id: CustodyId,
    phase: CustodyPhase,
    timeout: Duration,
) -> CustodyReport {
    assert!(
        wait_until(timeout, || {
            registry
                .status(id)
                .is_some_and(|report| report.phase == phase)
        }),
        "entry {id:?} did not reach {phase:?}: {:?}",
        registry.status(id)
    );
    registry.status(id).expect("entry retained")
}

pub(super) fn quarantine_lease_ids(registry: &CustodyRegistry<FakeBackend>) -> Vec<u64> {
    let mut ids: Vec<u64> = registry
        .inner
        .quarantine
        .lock()
        .unwrap()
        .values()
        .map(|owner| owner.get().id())
        .collect();
    ids.sort_unstable();
    ids
}

pub(super) fn terminal_retained_len(registry: &CustodyRegistry<FakeBackend>) -> usize {
    registry
        .inner
        .terminal_retained
        .lock()
        .unwrap()
        .len()
}

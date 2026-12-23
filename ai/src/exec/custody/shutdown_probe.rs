//! Per-core CLI subprocess fixtures. No native process or lease is created.
//! Reservation, rollback, authority lifetime, admission and shutdown are real.
//! Only terminal/late resource states are scripted (the lease transitions
//! themselves are exercised with the custody tests' fake backend).
use super::*;

#[derive(Default)]
pub(super) struct Counts {
    budgets: Mutex<Vec<Duration>>,
    pub(super) abandoned: AtomicUsize,
    panic: AtomicBool,
}
impl Counts {
    pub(super) fn record(&self, budget: Duration) {
        self.budgets.lock().unwrap().push(budget);
        assert!(
            !self.panic.load(Ordering::SeqCst),
            "injected shutdown unwind"
        );
    }
}

pub enum Stage {
    Failed,
    Running,
    Pending,
    Late,
    Fault,
    Evicted,
    Disposing,
    Panic,
}

pub trait Probe {
    fn calls(&self) -> (Vec<Duration>, usize);
    fn closed(&self) -> bool;
    fn stage(&self, stage: Stage) -> Box<dyn FnOnce() + Send>;
}

impl<B: CustodyBackend> Probe for CustodyRegistry<B> {
    fn calls(&self) -> (Vec<Duration>, usize) {
        (
            self.inner.probe.budgets.lock().unwrap().clone(),
            self.inner.probe.abandoned.load(Ordering::SeqCst),
        )
    }
    fn closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }
    fn stage(&self, stage: Stage) -> Box<dyn FnOnce() + Send> {
        if matches!(stage, Stage::Panic) {
            self.inner.probe.panic.store(true, Ordering::SeqCst);
            return Box::new(|| {});
        }
        if matches!(stage, Stage::Fault) {
            self.inner.set_deposit_accounting_fault();
            return Box::new(|| {});
        }
        let control = ExecControl::new();
        let dispatch = DispatchId::mint();
        let reservation = self
            .reserve(dispatch, ExecutionId(77), control.clone())
            .unwrap();
        let id = reservation.id();
        let shared = reservation.shared.clone();
        match stage {
            Stage::Running => Box::new(move || {
                assert!(control.is_cancelled());
                reservation.cancel_no_spawn();
            }),
            Stage::Failed => {
                reservation.mark_post_fork();
                drop(reservation);
                Box::new(|| {})
            }
            Stage::Late | Stage::Pending => {
                let deposit = reservation.deposit_handle();
                reservation.cancel_no_spawn();
                let registry = self.clone();
                Box::new(move || {
                    if matches!(stage, Stage::Late) {
                        let mut map = registry.map_lock();
                        let mut s = shared.lock();
                        s.phase = CustodyPhase::Failed;
                        s.owner = retained("late_deposit_unclaimed");
                        s.control = None;
                        map.entries.insert(id, shared.clone());
                        map.by_dispatch.insert(dispatch, id);
                    }
                    drop(deposit);
                })
            }
            Stage::Disposing | Stage::Evicted => {
                reservation.mark_reclaimed(None, None);
                let mut s = shared.lock();
                if matches!(stage, Stage::Evicted) {
                    s.report_evicted = true;
                    s.owner = retained("release_reclaimed");
                } else {
                    s.owner = ResourceState::Disposing;
                }
                drop(s);
                Box::new(move || shared.lock().owner = ResourceState::Disposed)
            }
            _ => unreachable!(),
        }
    }
}

fn retained(operation: &'static str) -> ResourceState {
    ResourceState::Retained {
        operation,
        reason: "unsafe panic detail /secret".into(),
        panicked: true,
    }
}

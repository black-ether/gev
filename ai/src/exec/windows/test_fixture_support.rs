use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::ExecControl;

static ACTIVE_RECLAIMERS: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_SUPERVISORS: AtomicUsize = AtomicUsize::new(0);
static NEXT_SUPERVISOR_ID: AtomicU64 = AtomicU64::new(1);
static ACTIVE_SUPERVISOR_CONTROLS: Mutex<Vec<(u64, ExecControl)>> = Mutex::new(Vec::new());

pub(crate) struct ReclaimerGuard;

impl ReclaimerGuard {
    pub(crate) fn enter() -> ReclaimerGuard {
        ACTIVE_RECLAIMERS.fetch_add(1, Ordering::SeqCst);
        ReclaimerGuard
    }
}

impl Drop for ReclaimerGuard {
    fn drop(&mut self) {
        ACTIVE_RECLAIMERS.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) struct SupervisorGuard {
    id: u64,
}

impl SupervisorGuard {
    pub(crate) fn enter(control: ExecControl) -> SupervisorGuard {
        let id = NEXT_SUPERVISOR_ID.fetch_add(1, Ordering::SeqCst);
        ACTIVE_SUPERVISOR_CONTROLS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((id, control));
        ACTIVE_SUPERVISORS.fetch_add(1, Ordering::SeqCst);
        SupervisorGuard { id }
    }
}

impl Drop for SupervisorGuard {
    fn drop(&mut self) {
        ACTIVE_SUPERVISOR_CONTROLS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(id, _)| *id != self.id);
        ACTIVE_SUPERVISORS.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) fn active_reclaimers() -> usize {
    ACTIVE_RECLAIMERS.load(Ordering::SeqCst)
}

pub(crate) fn active_supervisors() -> usize {
    ACTIVE_SUPERVISORS.load(Ordering::SeqCst)
}

pub(crate) fn cancel_active_supervisors() {
    let controls: Vec<ExecControl> = ACTIVE_SUPERVISOR_CONTROLS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(_, control)| control.clone())
        .collect();
    for control in controls {
        control.cancel();
    }
}

pub(crate) fn wait_reclaimers_idle() {
    let deadline = Instant::now() + Duration::from_secs(5);
    while ACTIVE_RECLAIMERS.load(Ordering::SeqCst) != 0 {
        assert!(
            Instant::now() < deadline,
            "previous Windows reclaimer did not exit before next fixture"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub(crate) fn wait_workers_idle() -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while ACTIVE_RECLAIMERS.load(Ordering::SeqCst) != 0
        || ACTIVE_SUPERVISORS.load(Ordering::SeqCst) != 0
    {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

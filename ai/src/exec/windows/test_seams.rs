use std::cell::Cell;
use std::collections::HashMap;

use super::native::SystemCommitCounters;
use super::resources::WindowsResourcePolicy;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

pub(crate) const STAGE_AFTER_CREATION: u8 = 1;
pub(crate) const STAGE_AFTER_ASSIGNMENT: u8 = 2;
pub(crate) const STAGE_BEFORE_FINAL_PRE_RESUME: u8 = 3;

static PANIC_BEFORE_ACQUISITION: AtomicBool = AtomicBool::new(false);
static PANIC_AFTER_ACQUISITION_SUCCESS: AtomicBool = AtomicBool::new(false);
static PANIC_AFTER_PUBLICATION: AtomicBool = AtomicBool::new(false);
pub(super) static DENY_TERMINATE: AtomicBool = AtomicBool::new(false);
pub(super) static DENY_EXIT_CODE: AtomicBool = AtomicBool::new(false);
pub(super) static CLEANUP_CALLS: AtomicUsize = AtomicUsize::new(0);
pub(super) static QUERY_CALLS: AtomicUsize = AtomicUsize::new(0);
pub(super) static ABANDONED_JOB: AtomicUsize = AtomicUsize::new(0);
pub(super) static PANIC_BEFORE_RESERVE: AtomicBool = AtomicBool::new(false);
static PANIC_BEFORE_ARMING: AtomicBool = AtomicBool::new(false);
static PANIC_BEFORE_CLOSE: AtomicBool = AtomicBool::new(false);
static CAPTURE_SPAWN_ARMED: AtomicBool = AtomicBool::new(false);
static CANCEL_STAGE: AtomicU64 = AtomicU64::new(0);
static PRE_RESUME_BARRIER_ARMED: AtomicBool = AtomicBool::new(false);
static PRE_RESUME_BARRIER_ENTERED: AtomicBool = AtomicBool::new(false);
static PRE_RESUME_BARRIER_RELEASED: AtomicBool = AtomicBool::new(false);
static FORCE_ASSIGNMENT_UNKNOWN: AtomicBool = AtomicBool::new(false);
static CHILD_HANDLES_CLOSED: AtomicBool = AtomicBool::new(false);
static FORCED_ASSIGNMENT_FAILURE: Mutex<Option<u32>> = Mutex::new(None);
static FORCED_RESUME: Mutex<Option<(u32, u32)>> = Mutex::new(None);
static JOB_QUERY_FAILURE: Mutex<Option<(u32, usize)>> = Mutex::new(None);
static FORCED_JOB_CREATION_FAILURE: Mutex<Option<u32>> = Mutex::new(None);
static FORCED_JOB_CONFIGURATION_FAILURE: Mutex<Option<u32>> = Mutex::new(None);
static FORCED_MEASUREMENT_FAILURE: Mutex<Option<u32>> = Mutex::new(None);
static FORCED_MEASUREMENT_SNAPSHOT: Mutex<Option<SystemCommitCounters>> = Mutex::new(None);
static FORCED_RESOURCE_POLICY: Mutex<Option<WindowsResourcePolicy>> = Mutex::new(None);
static MEASUREMENT_CALLS: AtomicUsize = AtomicUsize::new(0);
static FORCED_ATTRIBUTE_LIST_FAILURE: Mutex<Option<u32>> = Mutex::new(None);
static CLEANUP_PANIC_MESSAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static CAPTURED_SPAWN: Mutex<Option<CapturedSpawn>> = Mutex::new(None);
static HANDLE_PROBE_FAILURE: Mutex<Option<u32>> = Mutex::new(None);
static PANIC_ON_CAPTURED_PROCESS_CLOSE: AtomicBool = AtomicBool::new(false);
static LAST_SETUP_JOB: Mutex<Option<usize>> = Mutex::new(None);
static PROTECT_NEXT_SETUP_JOB: AtomicBool = AtomicBool::new(false);
static JOB_TERMINATION_OBSERVATIONS: Mutex<Vec<String>> = Mutex::new(Vec::new());
// Last tracked state per numeric handle value: true while an owned value
// was acquired, false after successful native close. Tracking acquisition
// prevents a later reused handle slot from being mistaken for an earlier
// closed handle.
static HANDLE_STATES: Mutex<Option<HashMap<usize, bool>>> = Mutex::new(None);

static ASSIGN_CALLS: AtomicUsize = AtomicUsize::new(0);
static RESUME_CALLS: AtomicUsize = AtomicUsize::new(0);
static TERMINATE_JOB_CALLS: AtomicUsize = AtomicUsize::new(0);
static TERMINATE_PROCESS_CALLS: AtomicUsize = AtomicUsize::new(0);
static GLOBAL_CLOSE_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static CLOSE_ATTEMPTS: Cell<usize> = const { Cell::new(0) };
}

/// Handles captured immediately after confirmed acquisition ownership was
/// recorded, for test-only observation of non-inheritance and disposal.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CapturedSpawn {
    pub(crate) process_id: u32,
    pub(crate) job: usize,
    pub(crate) process: usize,
    pub(crate) thread: usize,
    pub(crate) child_stdin: usize,
    pub(crate) child_stdout: usize,
}

pub(crate) fn arm_panic_before_acquisition() {
    PANIC_BEFORE_ACQUISITION.store(true, Ordering::SeqCst);
}

pub(crate) fn arm_panic_after_acquisition_success() {
    PANIC_AFTER_ACQUISITION_SUCCESS.store(true, Ordering::SeqCst);
}

pub(crate) fn arm_panic_after_publication() {
    PANIC_AFTER_PUBLICATION.store(true, Ordering::SeqCst);
}

pub(crate) fn arm_panic_before_arming() {
    PANIC_BEFORE_ARMING.store(true, Ordering::SeqCst);
}

pub(crate) fn maybe_panic_before_arming() {
    if PANIC_BEFORE_ARMING.swap(false, Ordering::SeqCst) {
        panic!("ownership test seam: panic after setup before arming");
    }
}

pub(crate) fn arm_panic_before_close() {
    PANIC_BEFORE_CLOSE.store(true, Ordering::SeqCst);
}

pub(crate) fn maybe_panic_before_close() {
    if PANIC_BEFORE_CLOSE.swap(false, Ordering::SeqCst) {
        panic!("ownership test seam: panic immediately before native CloseHandle");
    }
}

/// Deterministic fault seam inside the protected acquisition operation
/// after arming but before the acquisition attempt is marked. Unwinding
/// here must roll back as no-spawn without fabricating ownership.
pub(crate) fn maybe_panic_before_acquisition_attempt() {
    if PANIC_BEFORE_ACQUISITION.swap(false, Ordering::SeqCst) {
        panic!("ownership test seam: panic after arming before acquisition");
    }
}

/// Deterministic fault seam after confirmed acquisition success has been
/// recorded in the lease, but before normal publication returns to the
/// caller. Unwinding here must retain the actual handles.
pub(crate) fn maybe_panic_after_acquisition_success() {
    if PANIC_AFTER_ACQUISITION_SUCCESS.swap(false, Ordering::SeqCst) {
        panic!(
            "ownership test seam: panic after confirmed acquisition success before publication"
        );
    }
}

/// Deterministic fault seam immediately after publication: simulates a
/// panic while the published owner is live, exercising deposit/quarantine
/// without destructive Drop cleanup.
pub(crate) fn maybe_panic_after_publication() {
    if PANIC_AFTER_PUBLICATION.swap(false, Ordering::SeqCst) {
        panic!("ownership test seam: panic after publication");
    }
}

pub(crate) fn arm_capture_spawn() {
    CAPTURE_SPAWN_ARMED.store(true, Ordering::SeqCst);
    *CAPTURED_SPAWN.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

// Hold the actual acquisition window after ownership is recorded and before
// assignment or parent-side stdio disposal. Dropping the sender also releases
// the supervisor if an assertion unwinds in the observing thread.
static CAPTURE_RELEASE: Mutex<Option<std::sync::mpsc::Receiver<()>>> = Mutex::new(None);

pub(crate) fn pause_captured_spawn() -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    *CAPTURE_RELEASE.lock().unwrap() = Some(rx);
    arm_capture_spawn();
    tx
}

pub(crate) fn maybe_capture_spawn(
    process_id: u32,
    job: Option<usize>,
    process: Option<usize>,
    thread: Option<usize>,
    child_stdin: Option<usize>,
    child_stdout: Option<usize>,
) {
    if CAPTURE_SPAWN_ARMED.swap(false, Ordering::SeqCst) {
        for raw in [job, process, thread, child_stdin, child_stdout]
            .into_iter()
            .flatten()
        {
            note_handle_open(raw as super::HANDLE);
        }
        *CAPTURED_SPAWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(CapturedSpawn {
            process_id,
            job: job.unwrap_or(0),
            process: process.unwrap_or(0),
            thread: thread.unwrap_or(0),
            child_stdin: child_stdin.unwrap_or(0),
            child_stdout: child_stdout.unwrap_or(0),
        });
        let release = CAPTURE_RELEASE.lock().unwrap().take();
        if let Some(rx) = release {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(5));
        }
    }
}

pub(crate) fn captured_spawn() -> Option<CapturedSpawn> {
    *CAPTURED_SPAWN.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn arm_cancel_at(stage: u8) {
    CANCEL_STAGE.store(stage as u64, Ordering::SeqCst);
}

pub(crate) fn arm_pre_resume_barrier() {
    PRE_RESUME_BARRIER_ENTERED.store(false, Ordering::SeqCst);
    PRE_RESUME_BARRIER_RELEASED.store(false, Ordering::SeqCst);
    PRE_RESUME_BARRIER_ARMED.store(true, Ordering::SeqCst);
}

pub(crate) fn release_pre_resume_barrier() {
    PRE_RESUME_BARRIER_RELEASED.store(true, Ordering::SeqCst);
}

pub(crate) fn reset_pre_resume_barrier() {
    PRE_RESUME_BARRIER_ARMED.store(false, Ordering::SeqCst);
    PRE_RESUME_BARRIER_RELEASED.store(true, Ordering::SeqCst);
}

pub(crate) fn maybe_block_before_final_pre_resume() {
    if PRE_RESUME_BARRIER_ARMED.swap(false, Ordering::SeqCst) {
        PRE_RESUME_BARRIER_ENTERED.store(true, Ordering::SeqCst);
        while !PRE_RESUME_BARRIER_RELEASED.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

pub(crate) fn pre_resume_barrier_entered() -> bool {
    PRE_RESUME_BARRIER_ENTERED.load(Ordering::SeqCst)
}

pub(crate) fn maybe_cancel_at(stage: u8, control: &super::ExecControl) {
    if CANCEL_STAGE
        .compare_exchange(stage as u64, 0, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        control.cancel();
    }
}

pub(crate) fn note_child_handles_closed() {
    CHILD_HANDLES_CLOSED.store(true, Ordering::SeqCst);
}

pub(crate) fn child_handles_closed() -> bool {
    CHILD_HANDLES_CLOSED.load(Ordering::SeqCst)
}

pub(crate) fn arm_assignment_unknown() {
    FORCE_ASSIGNMENT_UNKNOWN.store(true, Ordering::SeqCst);
}

pub(crate) fn take_assignment_unknown() -> bool {
    FORCE_ASSIGNMENT_UNKNOWN.swap(false, Ordering::SeqCst)
}

pub(crate) fn arm_assignment_failure(error: u32) {
    *FORCED_ASSIGNMENT_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(error);
}

pub(crate) fn arm_job_creation_failure(error: u32) {
    *FORCED_JOB_CREATION_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(error);
}

pub(crate) fn take_job_creation_failure() -> Option<u32> {
    FORCED_JOB_CREATION_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub(crate) fn arm_job_configuration_failure(error: u32) {
    *FORCED_JOB_CONFIGURATION_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(error);
}

pub(crate) fn take_job_configuration_failure() -> Option<u32> {
    FORCED_JOB_CONFIGURATION_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub(crate) fn arm_attribute_list_failure(error: u32) {
    *FORCED_ATTRIBUTE_LIST_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(error);
}

pub(crate) fn take_attribute_list_failure() -> Option<u32> {
    FORCED_ATTRIBUTE_LIST_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub(super) fn arm_measurement_failure(error: u32) {
    *FORCED_MEASUREMENT_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(error);
}

pub(super) fn take_measurement_failure() -> Option<u32> {
    FORCED_MEASUREMENT_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub(super) fn arm_measurement_snapshot(counters: SystemCommitCounters) {
    *FORCED_MEASUREMENT_SNAPSHOT
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(counters);
}

pub(super) fn take_measurement_snapshot() -> Option<SystemCommitCounters> {
    FORCED_MEASUREMENT_SNAPSHOT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub(super) fn arm_resource_policy(policy: WindowsResourcePolicy) {
    *FORCED_RESOURCE_POLICY
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(policy);
}

pub(super) fn resource_policy(default: WindowsResourcePolicy) -> WindowsResourcePolicy {
    FORCED_RESOURCE_POLICY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .unwrap_or(default)
}

pub(super) fn note_measurement_call() {
    MEASUREMENT_CALLS.fetch_add(1, Ordering::SeqCst);
}

pub(super) fn measurement_calls() -> usize {
    MEASUREMENT_CALLS.load(Ordering::SeqCst)
}

pub(crate) fn arm_handle_probe_failure(error: u32) {
    *HANDLE_PROBE_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(error);
}

pub(crate) fn take_handle_probe_failure() -> Option<u32> {
    HANDLE_PROBE_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub(crate) fn arm_panic_on_captured_process_close() {
    PANIC_ON_CAPTURED_PROCESS_CLOSE.store(true, Ordering::SeqCst);
}

pub(crate) fn maybe_panic_on_captured_process_close(raw: super::HANDLE) {
    if PANIC_ON_CAPTURED_PROCESS_CLOSE.load(Ordering::SeqCst)
        && captured_spawn()
            .is_some_and(|captured| captured.process == raw as usize)
        && PANIC_ON_CAPTURED_PROCESS_CLOSE.swap(false, Ordering::SeqCst)
    {
        panic!("ownership test seam: panic before closing captured process after proof");
    }
}

pub(crate) fn arm_capture_setup_job() {
    *LAST_SETUP_JOB.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(crate) fn note_setup_job(raw: super::HANDLE) {
    *LAST_SETUP_JOB.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(raw as usize);
}

pub(crate) fn setup_job_raw() -> Option<usize> {
    *LAST_SETUP_JOB.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn arm_protect_next_setup_job() {
    PROTECT_NEXT_SETUP_JOB.store(true, Ordering::SeqCst);
}

pub(crate) fn maybe_protect_setup_job(raw: super::HANDLE) {
    if PROTECT_NEXT_SETUP_JOB.swap(false, Ordering::SeqCst) {
        let mask = windows_sys::Win32::Foundation::HANDLE_FLAG_PROTECT_FROM_CLOSE;
        // SAFETY: `raw` is a newly acquired valid job handle in a test.
        let ok = unsafe {
            windows_sys::Win32::Foundation::SetHandleInformation(raw, mask, mask)
        };
        assert_ne!(ok, 0, "protect setup job handle");
    }
}

pub(crate) fn note_job_termination_observation(
    leader_signaled: bool,
    active: Option<u32>,
    assignment: super::AssignmentState,
    query_error: Option<u32>,
) {
    JOB_TERMINATION_OBSERVATIONS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(format!(
            "leader_signaled={leader_signaled} active={active:?} assignment={assignment:?} query_error={query_error:?}"
        ));
}

pub(crate) fn job_termination_observations() -> Vec<String> {
    JOB_TERMINATION_OBSERVATIONS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub(crate) fn note_handle_open(raw: super::HANDLE) {
    HANDLE_STATES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(raw as usize, true);
}

pub(crate) fn note_closed_handle(raw: super::HANDLE) {
    HANDLE_STATES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(raw as usize, false);
}

pub(crate) fn handle_was_closed(raw: super::HANDLE) -> bool {
    HANDLE_STATES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|states| states.get(&(raw as usize)).copied())
        == Some(false)
}

pub(crate) fn reset_blocking_faults_for_teardown() {
    PANIC_BEFORE_ACQUISITION.store(false, Ordering::SeqCst);
    PANIC_AFTER_ACQUISITION_SUCCESS.store(false, Ordering::SeqCst);
    PANIC_AFTER_PUBLICATION.store(false, Ordering::SeqCst);
    DENY_TERMINATE.store(false, Ordering::SeqCst);
    DENY_EXIT_CODE.store(false, Ordering::SeqCst);
    ABANDONED_JOB.store(0, Ordering::SeqCst);
    PANIC_BEFORE_RESERVE.store(false, Ordering::SeqCst);
    PANIC_BEFORE_ARMING.store(false, Ordering::SeqCst);
    PANIC_BEFORE_CLOSE.store(false, Ordering::SeqCst);
    PANIC_ON_CAPTURED_PROCESS_CLOSE.store(false, Ordering::SeqCst);
    CANCEL_STAGE.store(0, Ordering::SeqCst);
    PRE_RESUME_BARRIER_ARMED.store(false, Ordering::SeqCst);
    PRE_RESUME_BARRIER_ENTERED.store(false, Ordering::SeqCst);
    PRE_RESUME_BARRIER_RELEASED.store(true, Ordering::SeqCst);
    *JOB_QUERY_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    CLEANUP_PANIC_MESSAGES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

pub(crate) fn arm_cleanup_panic(message: &str) {
    CLEANUP_PANIC_MESSAGES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(message.to_string());
}

pub(crate) fn maybe_panic_in_cleanup() {
    let message = {
        let mut messages = CLEANUP_PANIC_MESSAGES
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if messages.is_empty() {
            None
        } else {
            Some(messages.remove(0))
        }
    };
    if let Some(message) = message {
        panic!("{message}");
    }
}

pub(crate) fn take_assignment_failure() -> Option<u32> {
    FORCED_ASSIGNMENT_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub(crate) fn arm_forced_resume(result: u32, last_error: u32) {
    *FORCED_RESUME.lock().unwrap_or_else(|e| e.into_inner()) = Some((result, last_error));
}

pub(crate) fn take_forced_resume() -> Option<(u32, u32)> {
    FORCED_RESUME
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub(crate) fn arm_job_query_failure(error: u32, calls: usize) {
    *JOB_QUERY_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = Some((error, calls));
}

pub(crate) fn clear_job_query_failure() {
    *JOB_QUERY_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(crate) fn take_job_query_failure() -> Option<u32> {
    let mut guard = JOB_QUERY_FAILURE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((error, remaining)) = guard.as_mut() else {
        return None;
    };
    let error = *error;
    if *remaining == usize::MAX {
        return Some(error);
    }
    if *remaining == 0 {
        *guard = None;
        return None;
    }
    *remaining -= 1;
    if *remaining == 0 {
        *guard = None;
    }
    Some(error)
}

pub(crate) fn note_assign_call() {
    ASSIGN_CALLS.fetch_add(1, Ordering::SeqCst);
}

pub(crate) fn note_resume_call() {
    RESUME_CALLS.fetch_add(1, Ordering::SeqCst);
}

pub(crate) fn note_terminate_job_call() {
    TERMINATE_JOB_CALLS.fetch_add(1, Ordering::SeqCst);
}

pub(crate) fn note_terminate_process_call() {
    TERMINATE_PROCESS_CALLS.fetch_add(1, Ordering::SeqCst);
}

pub(crate) fn assign_calls() -> usize {
    ASSIGN_CALLS.load(Ordering::SeqCst)
}

pub(crate) fn resume_calls() -> usize {
    RESUME_CALLS.load(Ordering::SeqCst)
}

pub(crate) fn terminate_job_calls() -> usize {
    TERMINATE_JOB_CALLS.load(Ordering::SeqCst)
}

pub(crate) fn terminate_process_calls() -> usize {
    TERMINATE_PROCESS_CALLS.load(Ordering::SeqCst)
}

pub(crate) fn note_close_attempt() {
    CLOSE_ATTEMPTS.with(|count| count.set(count.get() + 1));
    GLOBAL_CLOSE_ATTEMPTS.fetch_add(1, Ordering::SeqCst);
}

pub(crate) fn close_attempts() -> usize {
    CLOSE_ATTEMPTS.with(|count| count.get())
}

pub(crate) fn global_close_attempts() -> usize {
    GLOBAL_CLOSE_ATTEMPTS.load(Ordering::SeqCst)
}

pub(crate) fn reset_close_attempts() {
    CLOSE_ATTEMPTS.with(|count| count.set(0));
    GLOBAL_CLOSE_ATTEMPTS.store(0, Ordering::SeqCst);
}

pub(crate) fn reset_operation_counters() {
    CLEANUP_CALLS.store(0, Ordering::SeqCst);
    QUERY_CALLS.store(0, Ordering::SeqCst);
    ASSIGN_CALLS.store(0, Ordering::SeqCst);
    RESUME_CALLS.store(0, Ordering::SeqCst);
    TERMINATE_JOB_CALLS.store(0, Ordering::SeqCst);
    TERMINATE_PROCESS_CALLS.store(0, Ordering::SeqCst);
    GLOBAL_CLOSE_ATTEMPTS.store(0, Ordering::SeqCst);
    MEASUREMENT_CALLS.store(0, Ordering::SeqCst);
    CHILD_HANDLES_CLOSED.store(false, Ordering::SeqCst);
    JOB_TERMINATION_OBSERVATIONS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    *HANDLE_STATES.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Reset every process-wide seam, switch, barrier and counter before a
/// fixture starts. Tests are internally serialized by `fixture_guard`, so
/// no unrelated test can arm, consume or reset another test's state.
pub(crate) fn reset_fixture_state() {
    *CAPTURE_RELEASE.lock().unwrap() = None;
    PANIC_BEFORE_ACQUISITION.store(false, Ordering::SeqCst);
    PANIC_AFTER_ACQUISITION_SUCCESS.store(false, Ordering::SeqCst);
    PANIC_AFTER_PUBLICATION.store(false, Ordering::SeqCst);
    DENY_TERMINATE.store(false, Ordering::SeqCst);
    DENY_EXIT_CODE.store(false, Ordering::SeqCst);
    ABANDONED_JOB.store(0, Ordering::SeqCst);
    PANIC_BEFORE_RESERVE.store(false, Ordering::SeqCst);
    PANIC_BEFORE_ARMING.store(false, Ordering::SeqCst);
    PANIC_BEFORE_CLOSE.store(false, Ordering::SeqCst);
    CAPTURE_SPAWN_ARMED.store(false, Ordering::SeqCst);
    CANCEL_STAGE.store(0, Ordering::SeqCst);
    PRE_RESUME_BARRIER_ARMED.store(false, Ordering::SeqCst);
    PRE_RESUME_BARRIER_ENTERED.store(false, Ordering::SeqCst);
    PRE_RESUME_BARRIER_RELEASED.store(true, Ordering::SeqCst);
    FORCE_ASSIGNMENT_UNKNOWN.store(false, Ordering::SeqCst);
    CHILD_HANDLES_CLOSED.store(false, Ordering::SeqCst);
    *FORCED_ASSIGNMENT_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *FORCED_RESUME.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *JOB_QUERY_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *FORCED_JOB_CREATION_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *FORCED_JOB_CONFIGURATION_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *FORCED_MEASUREMENT_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *FORCED_MEASUREMENT_SNAPSHOT
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *FORCED_RESOURCE_POLICY
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *FORCED_ATTRIBUTE_LIST_FAILURE
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    CLEANUP_PANIC_MESSAGES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    *CAPTURED_SPAWN.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *HANDLE_PROBE_FAILURE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    PANIC_ON_CAPTURED_PROCESS_CLOSE.store(false, Ordering::SeqCst);
    *LAST_SETUP_JOB.lock().unwrap_or_else(|e| e.into_inner()) = None;
    PROTECT_NEXT_SETUP_JOB.store(false, Ordering::SeqCst);
    reset_operation_counters();
    CLOSE_ATTEMPTS.with(|count| count.set(0));
}

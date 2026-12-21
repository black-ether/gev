//! Dedicated process. All observations below are test-only and inert
//! outside a measured iteration. Fixtures keep their own witness handles.
use super::*;
use crate::exec::custody::ResourceState;
use registered::{native_spec, retain_event, retain_pending};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{atomic::AtomicBool, Mutex};
use windows_sys::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, ERROR_NO_MORE_FILES};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessHandleCount, GetProcessId,
};

#[derive(Default)]
struct Trace {
    case: &'static str,
    start: Option<Instant>,
    micros: BTreeMap<&'static str, u128>,
    opened: usize,
    reader_handles: usize,
    live: BTreeMap<usize, &'static str>,
    allocations: i32,
    pending: i32,
    issued: usize,
    process: Option<TestProcess>,
    job: Option<OwnedHandle>,
    writer: Option<OwnedHandle>,
    gate: Option<Arc<AtomicBool>>,
    member: bool,
}

static TRACE: Mutex<Option<Trace>> = Mutex::new(None);

fn trace(f: impl FnOnce(&mut Trace)) {
    if let Some(t) = TRACE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        f(t);
    }
}

pub(in crate::exec::windows) fn deadline(start: Instant, deadline: Instant) {
    trace(|t| {
        t.start = Some(start);
        t.micros.insert("deadline", (deadline - start).as_micros());
    });
}

pub(in crate::exec::windows) fn stamp(label: &'static str) {
    trace(|t| {
        let us = t.start.unwrap().elapsed().as_micros();
        t.micros.entry(label).or_insert(us);
    });
}

pub(in crate::exec::windows) fn opened(handles: &[HANDLE], kind: &'static str) {
    trace(|t| {
        for &raw in handles {
            assert!(t.live.insert(raw as usize, kind).is_none());
            t.opened += 1;
            t.reader_handles += usize::from(kind == "reader");
        }
    });
}

pub(in crate::exec::windows) fn closed(raw: HANDLE) {
    trace(|t| {
        t.live.remove(&(raw as usize));
    });
}

pub(in crate::exec::windows) fn allocation(delta: i32) {
    trace(|t| {
        t.allocations += delta;
        assert!((0..=1).contains(&t.allocations));
        if delta < 0 {
            assert_eq!(t.pending, 0);
        }
    });
}

pub(in crate::exec::windows) fn operation(delta: i32) {
    trace(|t| {
        t.pending += delta;
        assert!((0..=1).contains(&t.pending));
        t.issued += usize::from(delta > 0);
    });
}

fn duplicate(raw: HANDLE) -> OwnedHandle {
    let mut out = ptr::null_mut();
    // SAFETY: caller holds the source through duplication in this process.
    unsafe {
        let me = GetCurrentProcess();
        assert_ne!(
            DuplicateHandle(me, raw, me, &mut out, 0, 0, DUPLICATE_SAME_ACCESS),
            0
        );
    }
    OwnedHandle::from_null_on_failure(out).unwrap()
}

pub(in crate::exec::windows) fn created(lease: &WindowsLease, pid: u32) {
    trace(|t| {
        let Some(process) = lease.process_raw() else {
            unreachable!()
        };
        assert_eq!(unsafe { GetProcessId(process) }, pid);
        let exact = TestProcess::open(pid);
        assert!(exact.is_alive());
        t.process = Some(exact);
        t.job = Some(duplicate(lease.job_raw().unwrap()));
        if t.case == "silent_writer" {
            t.writer = Some(duplicate(lease.child_stdout_raw().unwrap()));
        }
        for h in [process, lease.thread_raw().unwrap()] {
            assert!(t.live.insert(h as usize, "child").is_none());
            t.opened += 1;
        }
    });
}

pub(in crate::exec::windows) fn assigned(lease: &mut WindowsLease) {
    trace(|t| {
        let process = t.process.as_ref().unwrap();
        assert!(process.is_alive());
        assert!(process_is_in_job(process.raw(), t.job.as_ref().unwrap().raw().unwrap()).unwrap());
        t.member = true;
        if let Some(gate) = &t.gate {
            lease.reader.as_mut().unwrap().faults().gate = Some(gate.clone());
        }
    });
}

pub(in crate::exec::windows) fn control(control: &ExecControl, reader: &ReaderLease) {
    trace(|t| {
        if t.case == "cancel" && reader.pending_event().is_some() && !control.is_cancelled() {
            assert!(t.process.as_ref().unwrap().is_alive());
            t.micros
                .insert("trigger", t.start.unwrap().elapsed().as_micros());
            control.cancel();
        }
    });
}

#[derive(Debug, serde::Serialize)]
struct Snapshot {
    handles: u32,
    threads: std::collections::BTreeSet<u32>,
}

impl Snapshot {
    // Background threads present during warmup may retire. A falling
    // count must never mask an unrelated new thread. Registry workers
    // also have independent lifetime checks at each sample.
    fn matches(&self, warm: &Self, extra_handles: u32) -> bool {
        self.handles == warm.handles + extra_handles && self.threads.is_subset(&warm.threads)
    }
}

#[test]
fn retiring_threads_cannot_mask_new_survivors() {
    let warm = Snapshot {
        handles: 12,
        threads: [1, 2, 3].into(),
    };
    let mut after = Snapshot {
        handles: 12,
        threads: [1, 2].into(),
    };
    assert!(after.matches(&warm, 0));
    after.threads.insert(4);
    assert!(!after.matches(&warm, 0));
    after.threads.remove(&4);
    after.handles += 1;
    assert!(!after.matches(&warm, 0));
}

fn counts() -> Snapshot {
    let mut handles = 0;
    let mut threads = std::collections::BTreeSet::new();
    // SAFETY: the snapshot is independently owned, and every successful
    // enumeration step validates the field span before reading the PID.
    unsafe {
        assert_ne!(GetProcessHandleCount(GetCurrentProcess(), &mut handles), 0);
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        assert!(!snapshot.is_null() && snapshot != INVALID_HANDLE_VALUE);
        let mut entry = THREADENTRY32::default();
        let size = std::mem::size_of::<THREADENTRY32>() as u32;
        entry.dwSize = size;
        let mut ok = Thread32First(snapshot, &mut entry);
        while ok != 0 {
            assert!(
                entry.dwSize as usize
                    >= std::mem::offset_of!(THREADENTRY32, th32OwnerProcessID) + 4
            );
            if entry.th32OwnerProcessID == std::process::id() {
                threads.insert(entry.th32ThreadID);
            }
            entry.dwSize = size;
            ok = Thread32Next(snapshot, &mut entry);
        }
        let error = GetLastError();
        assert_ne!(CloseHandle(snapshot), 0);
        assert_eq!(error, ERROR_NO_MORE_FILES);
    }
    assert!(!threads.is_empty() && handles > 0);
    Snapshot { handles, threads }
}

fn baseline(expected: &Snapshot) -> Snapshot {
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        let actual = counts();
        if actual.matches(expected, 0) {
            return actual;
        }
        assert!(
            Instant::now() < end,
            "counts {actual:?}, expected {expected:?}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn sample(
    registry: &WindowsOwnershipRegistry,
    dir: &Path,
    index: usize,
    expected: Option<&Snapshot>,
) {
    let dispatch = fresh_dispatch();
    let (case, args): (_, &[&str]) = match index % 8 {
        0 => ("success", &["merged"]),
        1 => ("cancel", &["silent", "30000"]),
        2 => ("timeout", &["silent", "30000"]),
        3 => ("create_failure", &["exit", "0"]),
        4 => ("assignment_failure", &["exit", "0"]),
        5 => ("flood", &["flood", "128"]),
        6 => ("silent_writer", &["exit", "0"]),
        _ => ("retry", &["merged"]),
    };
    let mut spec = native_spec(dispatch, args, dir);
    match case {
        "timeout" => spec.timeout = Duration::from_millis(250),
        "create_failure" => spec.application = dir.join("absent.exe"),
        "assignment_failure" => test_seams::arm_assignment_failure(5),
        _ => {}
    }
    let gate = (case == "retry").then(|| Arc::new(AtomicBool::new(true)));
    *TRACE.lock().unwrap() = Some(Trace {
        case,
        gate: gate.clone(),
        ..Trace::default()
    });
    let run = execute_process(registry, dispatch, &mut spec, ExecControl::new());
    stamp("return");
    let returned = counts();
    let initial = registry
        .resources()
        .into_iter()
        .filter(|r| r.charged)
        .collect::<Vec<_>>();
    let mut witness = None;
    let mut job = None;
    let mut writer = None;
    trace(|t| {
        witness = t.process.take();
        job = t.job.take();
        writer = t.writer.take();
    });
    let mut job_count = None;
    let mut signaled = None;
    if case == "create_failure" {
        assert!(
            witness.is_none() && job.is_none() && registry.status_for_dispatch(dispatch).is_none()
        );
    } else {
        let mut exact = witness.unwrap();
        let job = job.unwrap();
        job_count = Some(query_job_active_processes(job.raw().unwrap()).unwrap());
        signaled = Some(exact.wait_signaled(Duration::ZERO));
        assert_eq!(job_count, Some(0));
        assert!(exact.wait_signaled(Duration::from_secs(2)));
        exact.handle.take().unwrap().close().unwrap();
        job.close().unwrap();
    }
    if let Some(writer) = writer {
        assert!(handle_is_open(writer.raw().unwrap()));
        writer.close().unwrap();
    }
    match case {
        "success" | "retry" => assert_eq!(run.result.outcome, ExecOutcome::Exited(259)),
        "cancel" => assert_eq!(run.result.outcome, ExecOutcome::Cancelled),
        "timeout" => assert_eq!(run.result.outcome, ExecOutcome::TimedOut),
        "create_failure" | "assignment_failure" => {
            assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)))
        }
        "flood" => {
            assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
            assert_eq!(run.result.output.raw_bytes_observed, 128 * 8192);
        }
        "silent_writer" => {
            assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
            assert_eq!(
                run.result.stream.unwrap().stop,
                crate::exec::StreamStop::Deadline
            );
        }
        _ => unreachable!(),
    }
    if let Some(gate) = gate {
        assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0].owner, ResourceState::Reclaimer);
        assert_eq!(initial[0].report.dispatch_id, dispatch);
        assert_eq!(initial[0].report.live_members, Some(0));
        trace(|t| assert_eq!((t.pending, t.allocations), (1, 1)));
        let queries = test_seams::QUERY_CALLS.load(Ordering::SeqCst);
        gate.store(false, Ordering::SeqCst);
        let report = wait_for_phase(registry, dispatch, CustodyPhase::Reclaimed);
        assert!(report.attempts >= 2);
        assert_eq!(test_seams::QUERY_CALLS.load(Ordering::SeqCst), queries);
    } else {
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert!(initial.is_empty());
    }
    let until = Instant::now() + Duration::from_secs(2);
    while registry.resources().iter().any(|r| r.charged) {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    let report = registry.status_for_dispatch(dispatch);
    if let Some(r) = &report {
        assert_eq!(r.phase, CustodyPhase::Reclaimed);
        if case != "retry" {
            assert_eq!(r.attempts, 1);
        }
        registry.acknowledge(r.custody_id);
    }
    stamp("settled");
    let t = TRACE.lock().unwrap().take().unwrap();
    assert!(t.live.is_empty(), "{case} live {:?}", t.live);
    assert_eq!((t.allocations, t.pending, t.reader_handles), (0, 0, 3));
    assert_eq!(t.opened, if case == "create_failure" { 6 } else { 8 });
    assert_eq!(
        t.member,
        !matches!(case, "create_failure" | "assignment_failure")
    );
    assert_eq!(test_fixture_support::active_reclaimers(), 1);
    assert_eq!(test_fixture_support::active_supervisors(), 0);
    // 1s scheduler/launch allowance under concurrent test load. Check
    // actual monotonic lower bounds as well as total and decision budgets.
    let allowance = 1_000_000;
    let times = &t.micros;
    let bound = combined::INLINE_BOUND.as_micros() + allowance;
    assert!(times["return"] <= times["deadline"] + bound);
    if case != "create_failure" {
        assert!(times["return"] - times["decision"] <= bound);
        assert!(times["completion"] >= times["drain"]);
        assert!(times["drain"] >= times["decision"]);
    }
    if matches!(case, "cancel" | "timeout" | "assignment_failure") {
        assert!(times["terminate"] >= times["decision"]);
    }
    if case == "cancel" {
        assert!(
            times["decision"] - times["trigger"] <= SUPERVISOR_POLL_SLICE.as_micros() + allowance
        );
    }
    if case == "timeout" {
        assert!(times["decision"] >= times["deadline"]);
        assert!(
            times["decision"] <= times["deadline"] + SUPERVISOR_POLL_SLICE.as_micros() + allowance
        );
    }
    if case == "silent_writer" {
        assert!(times["return"] - times["drain"] >= reader::DRAIN_BOUND.as_micros());
    }
    if let Some(expected) = expected {
        let after = baseline(expected);
        eprintln!(
            "SE2B1E {}",
            json!({
                "index": index, "case": case, "dispatch":dispatch.0, "us":times,
                "attempts":report.map(|r| r.attempts), "at_return":returned, "after":after,
                "member":t.member,"leader_signaled":signaled,"active_job":job_count,
                "opened_closed":t.opened,"reader_handles":t.reader_handles,"reads":t.issued,
                "pending":t.pending,"allocations":t.allocations,
                "reclaimer_at_return":initial.iter().map(|r| r.report.dispatch_id.0).collect::<Vec<_>>(),
                "charged_after":registry.resources().iter().filter(|r| r.charged).count(),
                "workers": [test_fixture_support::active_reclaimers(), test_fixture_support::active_supervisors()],
                "quarantine": initial.iter().filter(|r| r.owner==ResourceState::Quarantined).count(),
                "retained": initial.iter().filter(|r| matches!(r.owner,ResourceState::Retained{..})).count()
            })
        );
    }
}

fn retained_cohort() {
    let registry = WindowsOwnershipRegistry::with_capacity(2);
    let a = fresh_dispatch();
    let b = fresh_dispatch();
    let warm = registry
        .reserve_pre_creation(fresh_dispatch(), ExecutionId(0), ExecControl::new())
        .unwrap();
    warm.cancel_no_spawn();
    thread::sleep(Duration::from_millis(100));
    let before = counts();
    let (id, raw) = retain_event(&registry, a);
    let (reader_id, address, event) = retain_pending(&registry, b);
    registry.acknowledge(id);
    registry.acknowledge(reader_id);
    let after = counts();
    assert!(after.matches(&before, 4));
    let rows = registry.resources();
    assert_eq!(rows.len(), registry.capacity());
    assert!(rows
        .iter()
        .all(|r| r.charged && r.report.resources_not_reclaimed));
    for _ in 0..64 {
        let error = registry
            .reserve_pre_creation(fresh_dispatch(), ExecutionId(0), ExecControl::new())
            .err()
            .unwrap();
        assert!(error.contains("capacity"));
    }
    assert!(counts().matches(&after, 0));
    assert!(
        matches!(registry.shutdown(Duration::ZERO), ShutdownOutcome::Outstanding(r) if r.len() == 2)
    );
    eprintln!(
        "SE2B1E {}",
        json!({
            "cohort":"retained", "before":before, "after":after, "terminal_panic":a.0,
            "abandoned_pending":b.0, "charged":rows.len(), "refusals":64, "pending":1, "reader_handles":3
        })
    );
    let lease = registry.registry.take_fixture_lease(id).unwrap();
    assert_eq!(lease.child_stdin_raw(), Some(raw));
    close_manual(raw);
    let mut reader = registry
        .registry
        .take_fixture_lease(reader_id)
        .unwrap()
        .reader
        .unwrap();
    assert_eq!(reader.allocation(), address);
    assert_eq!(reader.pending_event(), Some(event));
    assert!(reader.cancel_and_reap(Instant::now() + Duration::from_secs(1)));
    reader.dispose();
    assert!(!reader.residual());
    assert!(counts().matches(&before, 0));
}

#[test]
fn warmed_mixed_resource_stability() {
    let _fixture = fixture_guard();
    let name = "exec::windows::tests::stability::warmed_mixed_resource_stability";
    if std::env::var("GEV_CUSTODY_CHILD").as_deref() != Ok(name) {
        return registered::isolated(name, Duration::from_secs(120));
    }
    let _ = helper_exe();
    let dir = temp_dir("stability");
    // Warm native initialization independently of the measured registry.
    let cold = counts();
    let preparation = WindowsOwnershipRegistry::fixture();
    for i in 0..8 {
        sample(&preparation, &dir, i, None);
    }
    drop(preparation);
    test_fixture_support::wait_reclaimers_idle();
    thread::sleep(Duration::from_millis(100));
    let before = counts();
    eprintln!("SE2B1E {}", json!({"cold":cold,"warm_no_registry":before}));
    let registry = WindowsOwnershipRegistry::new();
    for i in 0..8 {
        sample(&registry, &dir, i, None);
    }
    let warm = counts();
    eprintln!(
        "SE2B1E {}",
        json!({"before":before,"warm":warm, "capacity":registry.capacity()})
    );
    for i in 0..64 {
        sample(&registry, &dir, i, Some(&warm));
    }
    assert!(matches!(
        registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Drained
    ));
    drop(registry);
    test_fixture_support::wait_reclaimers_idle();
    eprintln!("SE2B1E {}", json!({"immediate_after_exit":counts()}));
    let after = baseline(&before);
    eprintln!("SE2B1E {}", json!({"post_drop":after}));
    retained_cohort();
    test_fixture_support::wait_reclaimers_idle();
    let final_counts = baseline(&before);
    eprintln!("SE2B1E {}", json!({"post_fixture":final_counts}));
}

#[test]
fn facade_workers_return_to_warm_baseline_and_shutdown_closes_admission() {
    use crate::exec::windows_shell::{resolve_windows_shell, ShellSelection};
    use crate::exec::{
        NullSink, PreparedExecRequest, RedactionConfig, ShellExecutor, WindowsShellExecutor,
    };

    let _fixture = fixture_guard();
    let name = "exec::windows::tests::stability::facade_workers_return_to_warm_baseline_and_shutdown_closes_admission";
    if std::env::var("GEV_CUSTODY_CHILD").as_deref() != Ok(name) {
        return registered::isolated(name, Duration::from_secs(60));
    }
    let shell = resolve_windows_shell(
        ShellSelection::Explicit("pwsh"),
        &std::env::vars_os().collect::<Vec<_>>(),
    )
    .unwrap();
    let request = |command: &str| PreparedExecRequest {
        execution_id: ExecutionId(1),
        dispatch_id: DispatchId::mint(),
        command: command.to_owned(),
        shell: shell.clone(),
        cwd: std::env::current_dir().unwrap(),
        env: vec![],
        timeout: Duration::from_secs(10),
        timeout_clamped: false,
        output_limits: OutputLimits::default(),
        redaction: RedactionConfig::new(vec!["private".into()]),
    };
    let executor = Arc::new(WindowsShellExecutor::new());
    let mut warm = None;
    for cycle in 0..4 {
        for case in ["output", "cancel", "timeout", "silent_writer"] {
            let mut req = match case {
                "output" => request("'private' + ('x' * 60000); exit 259"),
                "silent_writer" => request("exit 0"),
                _ => request("Start-Sleep 30"),
            };
            if case == "timeout" {
                req.timeout = Duration::from_millis(300);
            }
            let dispatch = req.dispatch_id;
            *TRACE.lock().unwrap() = Some(Trace {
                case,
                ..Trace::default()
            });
            let worker = executor.clone();
            let result =
                thread::spawn(move || worker.execute(req, ExecControl::new(), Arc::new(NullSink)))
                    .join()
                    .unwrap();
            let mut t = TRACE.lock().unwrap().take().unwrap();
            assert!(t.live.is_empty() && t.member);
            assert_eq!((t.allocations, t.pending, t.reader_handles), (0, 0, 3));
            let mut process = t.process.take().unwrap();
            assert!(process.wait_signaled(Duration::from_secs(2)));
            process.handle.take().unwrap().close().unwrap();
            let job = t.job.take().unwrap();
            assert_eq!(query_job_active_processes(job.raw().unwrap()).unwrap(), 0);
            job.close().unwrap();
            if let Some(writer) = t.writer.take() {
                writer.close().unwrap();
            }
            assert_eq!(result.cleanup, CleanupStatus::Complete);
            let stream = result.stream.unwrap();
            match case {
                "output" => {
                    assert_eq!(result.outcome, ExecOutcome::Exited(259));
                    assert_eq!(result.redactions, 1);
                    assert_eq!(result.output.capture, crate::exec::CaptureStatus::Truncated);
                }
                "cancel" => assert_eq!(result.outcome, ExecOutcome::Cancelled),
                "timeout" => assert_eq!(result.outcome, ExecOutcome::TimedOut),
                _ => {
                    assert_eq!(result.outcome, ExecOutcome::Exited(0));
                    assert_eq!(stream.stop, crate::exec::StreamStop::Deadline);
                    assert!(stream.unobserved_remaining_possible);
                }
            }
            assert_eq!(stream.complete, case != "silent_writer");
            assert!(executor.take_progress(dispatch).is_none());
            let report = executor.custody_status_for_dispatch(dispatch).unwrap();
            assert_eq!(report.phase, CustodyPhase::Reclaimed);
            executor.acknowledge_custody(report.custody_id);
            assert!(executor
                .resources()
                .iter()
                .all(|r| !r.charged && r.owner == ResourceState::Disposed));
            assert_eq!(test_fixture_support::active_reclaimers(), 1);
            if let Some(ref expected) = warm {
                baseline(expected);
            }
        }
        if cycle == 0 {
            warm = Some(counts());
        }
    }
    eprintln!("SE2b.3 warm {warm:?}, after 12 runs {:?}", counts());
    assert!(matches!(
        executor.shutdown(Duration::ZERO),
        ShutdownOutcome::Drained
    ));
    drop(executor);
    test_fixture_support::wait_reclaimers_idle();
    let recreated = WindowsShellExecutor::new();
    let req = request("exit 1");
    let dispatch = req.dispatch_id;
    let refused = recreated.execute(req, ExecControl::new(), Arc::new(NullSink));
    assert!(matches!(refused.outcome, ExecOutcome::SpawnFailed(ref s) if s.contains("shut down")));
    assert!(recreated.custody_status_for_dispatch(dispatch).is_none());
    assert_eq!(test_fixture_support::active_reclaimers(), 0);
}

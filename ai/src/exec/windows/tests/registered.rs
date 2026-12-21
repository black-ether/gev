use super::*;
use crate::exec::custody::ResourceState;

pub(super) fn native_spec(dispatch: DispatchId, args: &[&str], cwd: &Path) -> WindowsProcessSpec {
    let exe = helper_exe();
    WindowsProcessSpec {
        execution_id: ExecutionId(dispatch.0),
        application: exe.clone(),
        command_line: command_line(
            &exe,
            &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        ),
        cwd: cwd.to_owned(),
        environment_block: environment_block(&simple_env()),
        timeout: Duration::from_secs(5),
        timeout_clamped: false,
        stdio: None,
    }
}

pub(crate) fn isolated(name: &str, limit: Duration) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("GEV_CUSTODY_CHILD", name)
        .spawn()
        .unwrap();
    let end = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{name} failed: {status}");
            return;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{name} exceeded {limit:?}");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn admission_precedes_every_native_setup_and_empty_failure_rolls_back() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::with_capacity(1);
    let first = fresh_dispatch();
    let held = registry
        .reserve_pre_creation(first, ExecutionId(1), ExecControl::new())
        .unwrap();
    let dispatch = fresh_dispatch();
    let mut spec = native_spec(dispatch, &["merged"], &temp_dir("registered"));
    test_seams::reset_close_attempts();
    test_seams::arm_job_creation_failure(5);
    let refused = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    assert!(
        matches!(refused.result.outcome, ExecOutcome::SpawnFailed(ref s) if s.contains("capacity"))
    );
    assert_eq!(test_seams::global_close_attempts(), 0);
    assert!(registry.status_for_dispatch(dispatch).is_none());
    held.cancel_no_spawn();
    // The injected creation failure is still armed after refusal.
    let failed = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    assert!(matches!(failed.result.outcome, ExecOutcome::SpawnFailed(_)));
    assert_eq!(failed.result.cleanup, CleanupStatus::Complete);
    assert!(registry.resources().is_empty());
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert!(run.result.stream.is_some());
    assert_eq!(registry.resources()[0].owner, ResourceState::Disposed);
    assert!(!registry.resources()[0].charged);
}

pub(super) fn retain_event(
    registry: &WindowsOwnershipRegistry,
    dispatch: DispatchId,
) -> (CustodyId, HANDLE) {
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(dispatch.0), ExecControl::new())
        .unwrap();
    let raw = create_event_raw();
    let mut lease = WindowsLease::empty();
    lease.child_stdin = Some(OwnedHandle::from_null_on_failure(raw).unwrap());
    let id = pre.deposit_setup_residual(lease);
    assert_eq!(
        registry.status_for_dispatch(dispatch).unwrap().phase,
        CustodyPhase::Failed
    );
    test_seams::arm_panic_before_close();
    let report = registry.abandon(id).unwrap();
    assert_eq!(report.attempts, 0);
    assert!(report.resources_not_reclaimed);
    let row = registry
        .resources()
        .into_iter()
        .find(|r| r.report.custody_id == id)
        .unwrap();
    assert!(matches!(row.owner, ResourceState::Retained {
        operation: "dispose_abandoned", panicked: true, ref reason
    } if reason.contains("panic immediately before native CloseHandle")));
    assert!(row.charged && handle_is_open(raw));
    (id, raw)
}

pub(super) fn retain_pending(
    registry: &WindowsOwnershipRegistry,
    dispatch: DispatchId,
) -> (CustodyId, usize, HANDLE) {
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(dispatch.0), ExecControl::new())
        .unwrap();
    let mut reader = ReaderLease::registered(&pre.reservation);
    reader.prepare().unwrap();
    let address = reader.allocation();
    assert_eq!(
        reader.turn(
            Instant::now() + Duration::from_secs(1),
            || false,
            |_| unreachable!()
        ),
        reader::Turn::Pending
    );
    let event = reader.pending_event().unwrap();
    assert_eq!(unsafe { WaitForSingleObject(event, 0) }, WAIT_TIMEOUT);
    let mut lease = WindowsLease::empty();
    lease.reader = Some(reader);
    let id = pre.deposit_setup_residual(lease);
    assert_eq!(registry.abandon(id).unwrap().phase, CustodyPhase::Abandoned);
    let row = registry
        .resources()
        .into_iter()
        .find(|r| r.report.custody_id == id)
        .unwrap();
    assert!(row.charged && row.report.resources_not_reclaimed);
    assert!(matches!(
        row.owner,
        ResourceState::Retained {
            panicked: false,
            ..
        }
    ));
    (id, address, event)
}

#[test]
fn facade_loss_pending_io_and_terminal_hook_panic() {
    let _fixture = fixture_guard();
    let name = "exec::windows::tests::registered::facade_loss_pending_io_and_terminal_hook_panic";
    if std::env::var("GEV_CUSTODY_CHILD").as_deref() != Ok(name) {
        return isolated(name, Duration::from_secs(15));
    }
    let registry = WindowsOwnershipRegistry::new();
    let failed = fresh_dispatch();
    let pending = fresh_dispatch();
    let (id, raw) = retain_event(&registry, failed);
    let (reader_id, address, event) = retain_pending(&registry, pending);
    registry.acknowledge(id);
    registry.acknowledge(reader_id);
    assert!(registry.outstanding().is_empty());
    drop(registry);
    test_fixture_support::wait_reclaimers_idle();
    let registry = WindowsOwnershipRegistry::new();
    assert_eq!(registry.status_for_dispatch(failed).unwrap().custody_id, id);
    assert_eq!(
        registry.status_for_dispatch(pending).unwrap().custody_id,
        reader_id
    );
    assert_eq!(registry.resources().iter().filter(|r| r.charged).count(), 2);
    assert!(matches!(registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Outstanding(rows) if rows.len() == 2 && rows.iter().all(|r| r.resources_not_reclaimed)));
    assert_eq!(registry.abandon(id).unwrap().attempts, 0);
    assert_eq!(registry.abandon(reader_id).unwrap().attempts, 0);
    assert_eq!(unsafe { WaitForSingleObject(event, 0) }, WAIT_TIMEOUT);
    let retained = registry.registry.take_fixture_lease(id).unwrap();
    assert_eq!(retained.child_stdin_raw(), Some(raw));
    assert!(handle_is_open(raw));
    assert_eq!(
        retained.child_stdin.unwrap().close_state,
        HandleCloseState::Interrupted
    );
    assert!(registry.registry.take_fixture_lease(id).is_none());
    // Fixture only. The seam is positive proof that CloseHandle was never entered.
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
}

#[test]
fn active_shutdown_cancels_before_resume_without_releasing_ownership() {
    let _fixture = fixture_guard();
    let registry = Arc::new(WindowsOwnershipRegistry::with_capacity(1));
    let dispatch = fresh_dispatch();
    let spec = native_spec(dispatch, &["silent", "30000"], &temp_dir("active-shutdown"));
    test_seams::arm_pre_resume_barrier();
    let (rx, handle) = spawn_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
    wait_pre_resume_barrier_entered();
    let shutdown = registry.shutdown(Duration::ZERO);
    let rows = registry.resources();
    test_seams::release_pre_resume_barrier();
    let result = await_supervisor(rx, handle, Duration::from_secs(5));
    assert!(matches!(shutdown, ShutdownOutcome::Outstanding(ref entries)
        if entries.len() == 1 && entries[0].dispatch_id == dispatch));
    assert!(rows[0].charged && rows[0].owner == ResourceState::Active);
    assert_eq!(result.result.outcome, ExecOutcome::Cancelled);
    assert_eq!(result.resume_state, ResumeState::NotAttempted);
    assert_eq!(result.result.cleanup, CleanupStatus::Complete);
    assert!(matches!(
        registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Drained
    ));
    assert!(registry
        .reserve_pre_creation(fresh_dispatch(), ExecutionId(2), ExecControl::new())
        .is_err());
}

#[test]
fn unknown_creation_with_known_setup_keeps_both_facts_after_abandonment() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::with_capacity(1);
    let dispatch = fresh_dispatch();
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(1), ExecControl::new())
        .unwrap();
    let id = pre.custody_id();
    let job = create_private_job().unwrap();
    let raw = job.raw().unwrap();
    protect_handle(raw, true);
    let armed = pre.arm_process_output_slot_with_setup(job, test_child_stdio());
    let err = catch_unwind(AssertUnwindSafe(|| {
        let _ = armed.acquire_process(|_| panic!("unknown acquisition with setup"));
    }))
    .unwrap_err();
    assert_eq!(
        err.downcast_ref::<&str>(),
        Some(&"unknown acquisition with setup")
    );
    let row = &registry.resources()[0];
    assert!(row.charged && row.acquisition_unknown);
    assert_eq!(row.owner, ResourceState::Quarantined);
    assert_eq!(row.report.dispatch_id, dispatch);
    assert!(handle_is_open(raw));
    protect_handle(raw, false);
    assert!(registry.abandon(id).unwrap().resources_not_reclaimed);
    assert!(test_seams::handle_was_closed(raw));
    let row = &registry.resources()[0];
    assert!(row.charged && row.acquisition_unknown);
    assert_eq!(row.owner, ResourceState::UnknownAcquisition);
    assert!(matches!(
        registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Outstanding(_)
    ));
}

#[test]
fn facade_retains_all_diagnostics_across_eviction_recreation_and_shutdown() {
    use crate::exec::{ShellExecutor, WindowsShellExecutor};

    let _fixture = fixture_guard();
    let name = "exec::windows::tests::registered::facade_retains_all_diagnostics_across_eviction_recreation_and_shutdown";
    if std::env::var("GEV_CUSTODY_CHILD").as_deref() != Ok(name) {
        return isolated(name, Duration::from_secs(15));
    }
    let registry = WindowsOwnershipRegistry::new();
    let first = WindowsShellExecutor::new();
    let (panic_id, raw) = retain_event(&registry, fresh_dispatch());
    first.acknowledge_custody(panic_id);
    drop(first);

    let facade = WindowsShellExecutor::new();
    let reserve = || {
        registry
            .reserve_pre_creation(fresh_dispatch(), ExecutionId(1), ExecControl::new())
            .unwrap()
    };
    let event = || {
        let mut lease = WindowsLease::empty();
        lease.child_stdin = Some(create_event_handle());
        lease
    };
    // Two real owners for one dispatch. Only one can occupy by_dispatch.
    let pre = reserve();
    let duplicate = pre.deposit.clone();
    let original = pre.deposit_setup_residual(event());
    duplicate.on_owned_drop(event());
    let report = facade.custody_status(original).unwrap();
    let rows: Vec<_> = facade
        .resources()
        .into_iter()
        .filter(|r| r.report.dispatch_id == report.dispatch_id)
        .collect();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.charged));
    assert_eq!(rows[0].owner, ResourceState::Quarantined);
    assert!(matches!(
        rows[1].owner,
        ResourceState::Retained {
            operation: "duplicate_deposit",
            panicked: false,
            ..
        }
    ));
    let diagnostic = rows[1].report.custody_id;
    let unknown = reserve();
    let unknown_id = unknown.custody_id();
    assert!(catch_unwind(AssertUnwindSafe(|| {
        let _ = unknown
            .arm_process_output_slot()
            .acquire_process(|_| panic!("unknown"));
    }))
    .is_err());
    for id in [original, diagnostic, unknown_id] {
        assert_eq!(
            facade.abandon_custody(id).unwrap().phase,
            CustodyPhase::Abandoned
        );
        facade.acknowledge_custody(id);
    }
    // Apply report pressure without opening any processes.
    for _ in 0..registry.capacity() * 2 {
        let id = reserve().deposit_setup_residual(event());
        facade.abandon_custody(id).unwrap();
        facade.acknowledge_custody(id);
    }
    let rows = facade.resources();
    let retained = |id| rows.iter().find(|row| row.report.custody_id == id).unwrap();
    for id in [panic_id, diagnostic, unknown_id] {
        assert!(facade.custody_status(id).is_none());
        assert!(retained(id).charged && retained(id).report_evicted);
    }
    assert!(retained(unknown_id).acquisition_unknown);
    assert!(
        matches!(&retained(panic_id).owner, ResourceState::Retained {
        operation: "dispose_abandoned", reason, panicked: true
    } if reason.contains("panic immediately before native CloseHandle"))
    );
    assert!(facade.outstanding_custody().is_empty());
    assert!(matches!(facade.shutdown(Duration::ZERO),
        ShutdownOutcome::Outstanding(rows) if rows.len() == 3));
    assert!(handle_is_open(raw));
    // The interrupted close seam never entered the OS. Remove just the
    // two fixture handles after all accounting assertions.
    for id in [panic_id, diagnostic] {
        let lease = registry.registry.take_fixture_lease(id).unwrap();
        close_manual(lease.child_stdin_raw().unwrap());
    }
}

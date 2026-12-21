use super::*;

#[test]
fn confirmed_acquisition_unresolved_panic_deposits_actual_residual() {
    let _fixture = fixture_guard();
    test_seams::arm_capture_spawn();
    test_seams::arm_panic_after_acquisition_success();
    test_seams::arm_job_query_failure(5, usize::MAX);
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("confirmed-panic-unresolved");
    let marker = dir.join("ran");
    let pid_file = dir.join("pid");
    let ready = dir.join("ready");
    let exe = helper_exe();
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &[
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid_file.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        test_child_stdio(),
    );
    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    }));
    let payload = panic.expect_err("confirmed acquisition seam must unwind");
    assert!(test_payload_message(payload.as_ref()).contains("after confirmed acquisition success"));
    let captured = test_seams::captured_spawn().expect("captured confirmed spawn");
    assert!(!marker.exists());
    let report = registry
        .status_for_dispatch(dispatch)
        .expect("dispatch retained after confirmed acquisition panic");
    assert_eq!(report.attempts, 1);
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert!(report.last_error.is_some());
    assert!(handle_is_open(captured.process as HANDLE));
    assert!(handle_is_open(captured.job as HANDLE));
    assert_eq!(test_seams::terminate_process_calls(), 1);
    assert!(wait_process_handle(captured.process as HANDLE, 0).unwrap());
    let kills = test_seams::terminate_process_calls();
    let kills_job = test_seams::terminate_job_calls();
    let abandoned = registry
        .abandon(report.custody_id)
        .expect("abandon residual confirmed custody");
    assert_eq!(abandoned.attempts, report.attempts);
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert_eq!(test_seams::terminate_process_calls(), kills);
    assert_eq!(test_seams::terminate_job_calls(), kills_job);
}

#[test]
fn post_publication_cleanup_panic_preserves_original_payload_and_lease() {
    let _fixture = fixture_guard();
    test_seams::arm_capture_spawn();
    test_seams::arm_cleanup_panic("original publication cleanup panic");
    test_seams::arm_cleanup_panic("secondary emergency cleanup panic");
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("publication-panic");
    let exe = helper_exe();
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &["exit".to_string(), "0".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        test_child_stdio(),
    );
    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    }));
    let payload = panic.expect_err("supervision cleanup seam must unwind");
    assert!(
        test_payload_message(payload.as_ref()).contains("original publication cleanup panic"),
        "original panic payload was replaced"
    );
    let captured = test_seams::captured_spawn().expect("captured published spawn");
    let report = registry
        .status_for_dispatch(dispatch)
        .expect("dispatch retained after publication panic");
    assert_eq!(report.attempts, 2);
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert!(handle_is_open(captured.process as HANDLE));
    assert!(handle_is_open(captured.job as HANDLE));
    let abandoned = registry
        .abandon(report.custody_id)
        .expect("abandon residual published custody");
    assert_eq!(abandoned.attempts, report.attempts);
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
}

#[test]
fn secondary_cleanup_panic_does_not_abort_isolated_process() {
    let _fixture = fixture_guard();
    let exe = std::env::current_exe().expect("test executable");
    let mut child = Command::new(exe)
        .arg("--exact")
        .arg("exec::windows::tests::panic_cleanup_helper_body")
        .arg("--nocapture")
        .env("GEV_SE2B1B_PANIC_CLEANUP", "1")
        .spawn()
        .expect("spawn isolated panic-cleanup helper");
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll panic helper") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("panic-cleanup helper did not finish within watchdog");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(status.success(), "isolated panic-cleanup helper failed: {status:?}");
}

#[test]
fn protected_supplied_stdio_close_failure_blocks_completion_and_reclamation() {
    let _fixture = fixture_guard();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("protected-stdio");
    let exe = helper_exe();
    let stdio = test_child_stdio();
    let raw_stdout = stdio.stdout_raw().expect("supplied stdout raw");
    protect_handle(raw_stdout, true);
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &["exit".to_string(), "0".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        stdio,
    );
    let run = run_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
    assert!(
        matches!(run.result.cleanup, CleanupStatus::Failed(_)),
        "protected handle disposal must not report Complete: {:?}",
        run.result.cleanup
    );
    let report = registry
        .status_for_dispatch(dispatch)
        .expect("residual report retained");
    assert_ne!(report.phase, CustodyPhase::Reclaimed);
    assert!(handle_is_open(raw_stdout));
    let custody_id = run.result.custody_id.expect("residual custody token");
    let abandoned = registry.abandon(custody_id).expect("recorded abandonment");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert_ne!(abandoned.phase, CustodyPhase::Reclaimed);
    assert!(handle_is_open(raw_stdout));
    protect_handle(raw_stdout, false);
    close_manual(raw_stdout);
}

#[test]
fn protected_job_close_failure_blocks_reclamation_and_retains_actual_handle() {
    let _fixture = fixture_guard();
    test_seams::arm_capture_spawn();
    test_seams::arm_pre_resume_barrier();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("protected-job");
    let exe = helper_exe();
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &["exit".to_string(), "0".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        test_child_stdio(),
    );
    let (rx, thread) = spawn_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
    wait_pre_resume_barrier_entered();
    let captured = wait_captured_spawn(Duration::from_secs(2));
    let raw_job = captured.job as HANDLE;
    protect_handle(raw_job, true);
    test_seams::release_pre_resume_barrier();
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert!(
        matches!(run.result.cleanup, CleanupStatus::Failed(_)),
        "protected Job Object close must not report Complete: {:?}",
        run.result.cleanup
    );
    let report = registry
        .status_for_dispatch(dispatch)
        .expect("residual job report retained");
    assert_ne!(report.phase, CustodyPhase::Reclaimed);
    assert!(handle_is_open(raw_job));
    let custody_id = run.result.custody_id.expect("residual custody token");
    let abandoned = registry.abandon(custody_id).expect("recorded abandonment");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(handle_is_open(raw_job));
    protect_handle(raw_job, false);
    close_manual(raw_job);
}

#[test]
fn disposal_recovery_after_process_proof_does_not_repeat_termination() {
    let _fixture = fixture_guard();
    test_seams::arm_capture_spawn();
    test_seams::arm_pre_resume_barrier();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("recovery-no-ret");
    let exe = helper_exe();
    let control = ExecControl::new();
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &[
            "marker_run".to_string(),
            dir.join("ran").to_string_lossy().into_owned(),
            dir.join("pid").to_string_lossy().into_owned(),
            dir.join("ready").to_string_lossy().into_owned(),
            "30000".to_string(),
        ],
        &dir,
        &simple_env(),
        Duration::from_secs(10),
        test_child_stdio(),
    );
    let (rx, thread) = spawn_supervisor(registry.clone(), dispatch, spec, control.clone());
    wait_pre_resume_barrier_entered();
    let captured = wait_captured_spawn(Duration::from_secs(2));
    let raw_job = captured.job as HANDLE;
    protect_handle(raw_job, true);
    control.cancel();
    test_seams::release_pre_resume_barrier();
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
    assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
    let kills = test_seams::terminate_job_calls();
    assert_eq!(kills, 1, "positive process proof performed one termination");
    assert!(handle_is_open(raw_job));
    let custody_id = run.result.custody_id.expect("residual custody token");
    protect_handle(raw_job, false);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let reclaimed = registry
            .status(custody_id)
            .is_some_and(|report| report.phase == CustodyPhase::Reclaimed);
        if reclaimed && test_seams::handle_was_closed(raw_job) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "disposal recovery did not reclaim after clearing protection"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(test_seams::terminate_job_calls(), kills);
    assert_eq!(test_seams::terminate_process_calls(), 0);
    assert!(test_seams::handle_was_closed(raw_job));
}

#[test]
fn panic_immediately_before_native_close_retains_actual_lease_ownership() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let mut published = suspended_process_for_test(
        &registry,
        fresh_dispatch(),
        &temp_dir("panic-close"),
        create_private_job().expect("job"),
    );
    let lease = published.lease.as_mut().expect("published lease");
    let _ = lease.close_child_handles_explicitly();
    let _ = lease.close_thread_handle_explicitly();
    let raw_process = lease.process_raw().expect("process raw");
    let raw_job = lease.job_raw().expect("job raw");
    assert!(handle_is_open(raw_process));
    assert!(handle_is_open(raw_job));
    test_seams::reset_close_attempts();
    test_seams::arm_panic_before_close();
    let first = catch_unwind(AssertUnwindSafe(|| {
        WindowsBackend.release_reclaimed(lease);
    }));
    assert!(first.is_err(), "seam must unwind before native close");
    assert_eq!(lease.process_raw(), Some(raw_process));
    assert_eq!(lease.job_raw(), Some(raw_job));
    assert!(handle_is_open(raw_process));
    assert!(handle_is_open(raw_job));
    assert_eq!(test_seams::close_attempts(), 0);

    // Interrupted disposal is not blindly retried on a possibly stale
    // handle number; the actual residual remains in the borrowed lease.
    let second = catch_unwind(AssertUnwindSafe(|| {
        WindowsBackend.release_reclaimed(lease);
    }));
    assert!(second.is_err());
    assert_eq!(lease.process_raw(), Some(raw_process));
    // The interrupted process handle is not retried, while the independent
    // Job Object handle is safely disposed once.
    assert_eq!(lease.job_raw(), None);
    assert!(handle_is_open(raw_process));
    assert!(test_seams::handle_was_closed(raw_job));
    assert_eq!(test_seams::close_attempts(), 1);

    // Test teardown: terminate the suspended unassigned process and close
    // the manually retained native handle outside the interrupted lease.
    let process_slot = lease.process.take();
    assert_ne!(unsafe { TerminateProcess(raw_process, 99) }, 0);
    assert!(wait_process_handle(raw_process, 2000).unwrap());
    close_manual(raw_process);
    drop(process_slot);
    let _ = published.settle(None, None);
}

#[test]
fn panic_after_confirmed_acquisition_emergency_cleanup_settles_suspended_process() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_capture_spawn();
    test_seams::arm_panic_after_acquisition_success();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("panic-acquisition");
    let marker = dir.join("ran");
    let pid_file = dir.join("pid");
    let ready = dir.join("ready");
    let exe = helper_exe();
    let args = vec![
        "marker_run".to_string(),
        marker.to_string_lossy().into_owned(),
        pid_file.to_string_lossy().into_owned(),
        ready.to_string_lossy().into_owned(),
        "30000".to_string(),
    ];
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(2),
        test_child_stdio(),
    );
    let panic = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    }));
    assert!(
        panic.is_err(),
        "seam must unwind after confirmed acquisition"
    );
    assert!(!marker.exists());
    let report = registry
        .status_for_dispatch(dispatch)
        .expect("dispatch lookup survives acquisition panic");
    assert_eq!(report.attempts, 1);
    assert_eq!(report.phase, CustodyPhase::Reclaimed);
    let captured = wait_captured_spawn(Duration::from_secs(2));
    for raw in [
        captured.process,
        captured.thread,
        captured.job,
        captured.child_stdin,
        captured.child_stdout,
    ] {
        assert!(test_seams::handle_was_closed(raw as HANDLE));
    }
    // The exact suspended process was terminated by the emergency unwind
    // path; if the process object is still openable it must be signaled.
    let raw = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            captured.process_id,
        )
    };
    if !raw.is_null() {
        let handle = OwnedHandle::from_null_on_failure(raw).expect("reopened process");
        let signaled =
            unsafe { WaitForSingleObject(handle.raw().expect("raw"), 2000) == WAIT_OBJECT_0 };
        let _ = handle.close();
        assert!(
            signaled,
            "emergency unwind did not terminate suspended child"
        );
    }
    assert!(!marker.exists(), "suspended process must never resume");
}

#[test]
fn setup_panics_keep_actual_owners_on_both_sides_of_admission() {
    let _fixture = fixture_guard();
    for (admitted, secondary) in [(false, false), (false, true), (true, false)] {
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let io = test_child_stdio();
        let a = io.stdin_raw().unwrap();
        let b = io.stdout_raw().unwrap();
        let mut spec = make_spec(
            ExecutionId(dispatch.0), &helper_exe(), &[], &temp_dir("setup-owner"),
            &simple_env(), Duration::from_secs(5), io,
        );
        if admitted {
            test_seams::arm_capture_setup_job();
            test_seams::arm_job_configuration_failure(5);
        } else {
            protect_handle(b, true);
            test_seams::PANIC_BEFORE_RESERVE.store(true, Ordering::SeqCst);
        }
        if secondary || admitted {
            test_seams::arm_panic_before_close();
        }
        let err = catch_unwind(AssertUnwindSafe(|| {
            execute_process(&registry, dispatch, &mut spec, ExecControl::new())
        })).unwrap_err();
        let message = test_payload_message(err.as_ref());
        if admitted {
            assert!(message.contains("before native CloseHandle"));
            let j = test_seams::setup_job_raw().unwrap();
            let report = registry.status_for_dispatch(dispatch).unwrap();
            assert_eq!(report.phase, CustodyPhase::Failed);
            assert_eq!(query_job_active_processes(j as HANDLE), Ok(0));
            assert!(spec.stdio.is_none());
            assert_eq!(registry.abandon(report.custody_id).unwrap().phase, CustodyPhase::Abandoned);
            assert_eq!(test_seams::ABANDONED_JOB.load(Ordering::SeqCst), j);
            assert!(handle_is_open(j as HANDLE));
            close_manual(j as HANDLE); // seam interrupted before the actual syscall
        } else {
            assert_eq!(message, "pre-reservation");
            assert!(registry.status_for_dispatch(dispatch).is_none());
            let owner = spec.stdio.as_mut().unwrap();
            assert_eq!(owner.stdin_raw(), secondary.then_some(a));
            assert_eq!(owner.stdout_raw(), Some(b));
            assert!(handle_is_open(b));
            protect_handle(b, false);
            assert_eq!(owner.dispose_in_place().is_some(), secondary);
            assert!(owner.stdout_raw().is_none());
            if secondary {
                assert!(handle_is_open(a));
                close_manual(a);
            }
        }
    }
}

#[test]
fn prearm_panic_with_disposal_panic_preserves_original_and_residuals() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("prearm-double");
    let exe = helper_exe();
    let stdio = test_child_stdio();
    let stdin_raw = stdio.stdin_raw().expect("stdin raw");
    let stdout_raw = stdio.stdout_raw().expect("stdout raw");
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &["exit".to_string(), "0".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        stdio,
    );
    test_seams::arm_capture_setup_job();
    test_seams::arm_panic_before_arming();
    test_seams::arm_panic_before_close();
    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    }));
    let payload = panic.expect_err("pre-arming panic must be preserved");
    assert!(test_payload_message(payload.as_ref()).contains("before arming"));
    let job_raw = test_seams::setup_job_raw().expect("setup job captured") as HANDLE;
    let report = registry
        .status_for_dispatch(dispatch)
        .expect("residual setup custody retained after disposal panic");
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert!(handle_is_open(stdin_raw));
    assert!(handle_is_open(stdout_raw));
    assert!(handle_is_open(job_raw));
    let abandoned = registry
        .abandon(report.custody_id)
        .expect("recorded abandonment");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(test_seams::handle_was_closed(stdin_raw));
    assert!(test_seams::handle_was_closed(stdout_raw));
    // The job close was interrupted before native CloseHandle and is not
    // blindly retried against a potentially stale numeric value.
    assert!(handle_is_open(job_raw));
    close_manual(job_raw);
}

#[test]
fn native_creation_failure_with_disposal_panic_retains_residual() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("creation-disposal-panic");
    let exe = helper_exe();
    let stdio = test_child_stdio();
    let stdin_raw = stdio.stdin_raw().expect("stdin raw");
    let stdout_raw = stdio.stdout_raw().expect("stdout raw");
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &["exit".to_string(), "0".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        stdio,
    );
    spec.application = dir.join("absent.exe");
    test_seams::arm_panic_before_close();
    test_seams::reset_close_attempts();
    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    }));
    let payload = panic.expect_err("disposal panic must be preserved");
    assert!(test_payload_message(payload.as_ref()).contains("before native CloseHandle"));
    let report = registry
        .status_for_dispatch(dispatch)
        .expect("residual creation-failure custody retained");
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert!(handle_is_open(stdin_raw));
    assert!(test_seams::handle_was_closed(stdout_raw));
    let abandoned = registry
        .abandon(report.custody_id)
        .expect("recorded abandonment");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(handle_is_open(stdin_raw));
    close_manual(stdin_raw);
}

#[test]
fn emergency_post_proof_disposal_panic_preserves_original_and_retains_handles() {
    let _fixture = fixture_guard();
    let exe = helper_exe();
    for confirmed in [true, false] {
        test_seams::reset_fixture_state();
        test_seams::arm_capture_spawn();
        if confirmed {
            test_seams::arm_panic_after_acquisition_success();
        } else {
            test_seams::arm_cleanup_panic("original published panic");
        }
        test_seams::arm_panic_on_captured_process_close();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir(if confirmed {
            "emergency-confirmed"
        } else {
            "emergency-published"
        });
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), "0".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            test_child_stdio(),
        );
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        }));
        let payload = panic.expect_err("original panic must be resumed");
        let message = test_payload_message(payload.as_ref());
        if confirmed {
            assert!(message.contains("after confirmed acquisition success"), "{message}");
        } else {
            assert!(message.contains("original published panic"), "{message}");
            assert!(!message.contains("secondary process close"), "{message}");
        }
        let captured = test_seams::captured_spawn().expect("captured spawn");
        let process = captured.process as HANDLE;
        let job = captured.job as HANDLE;
        let report = registry
            .status_for_dispatch(dispatch)
            .expect("residual custody retained after emergency disposal panic");
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(handle_is_open(process), "process residual lost");
        assert!(handle_is_open(job), "job residual lost");
        assert!(wait_process_handle(process, 0).unwrap());
        let kills_before = (
            test_seams::terminate_process_calls(),
            test_seams::terminate_job_calls(),
        );
        if confirmed {
            assert_eq!(kills_before, (1, 0));
        }
        let abandoned = registry
            .abandon(report.custody_id)
            .expect("recorded abandonment");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        assert_eq!(
            (
                test_seams::terminate_process_calls(),
                test_seams::terminate_job_calls()
            ),
            kills_before,
            "abandonment/disposal must not repeat termination after proof"
        );
        assert!(test_seams::handle_was_closed(job), "job should dispose after unprotect/abandon");
        assert!(
            handle_is_open(process),
            "interrupted process close must not be blindly retried"
        );
        close_manual(process);
        drop(registry);
        test_fixture_support::wait_reclaimers_idle();
    }
    test_seams::reset_fixture_state();
}

use super::*;

#[test]
fn prelaunch_early_exits_close_supplied_standard_handles_exactly_once() {
    let _fixture = fixture_guard();
    let exe = helper_exe();
    let cases = [
        ("cancel", 2usize),
        ("expired", 2),
        ("overflow", 2),
        ("relative", 2),
        ("cwd", 2),
        ("command", 2),
        ("env", 2),
        ("closed", 2),
        ("job_create", 2),
        ("job_config", 3),
        ("attribute_list", 3),
        ("missing", 3),
    ];
    for (mode, expected_closes) in cases {
        test_seams::reset_operation_counters();
        test_seams::reset_close_attempts();
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let control = ExecControl::new();
        let dir = temp_dir(&format!("prelaunch-{mode}"));
        let (stdin_read, stdin_write) = create_pipe_pair();
        let _ = stdin_write.close();
        let (stdout_read, stdout_write) = create_pipe_pair();
        let mut spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["marker_run".to_string(), "unused".to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            WindowsChildStdio::new(stdin_read, stdout_write),
        );
        let stdin_raw = spec.stdio.as_ref().unwrap().stdin_raw().expect("stdin raw");
        let stdout_write_raw = spec.stdio.as_ref().unwrap().stdout_raw().expect("stdout raw");
        let stdout_read_raw = stdout_read.raw().expect("stdout read raw");
        match mode {
            "cancel" => control.cancel(),
            "expired" => spec.timeout = Duration::ZERO,
            "overflow" => spec.timeout = Duration::MAX,
            "relative" => spec.application = PathBuf::from("relative.exe"),
            "cwd" => spec.cwd = PathBuf::from("relative-dir"),
            "command" => spec.command_line.clear(),
            "env" => spec.environment_block.clear(),
            "closed" => {
                let _ = registry.shutdown(Duration::ZERO);
            }
            "job_create" => test_seams::arm_job_creation_failure(5),
            "job_config" => test_seams::arm_job_configuration_failure(5),
            "attribute_list" => test_seams::arm_attribute_list_failure(5),
            "missing" => spec.application = dir.join("absent.exe"),
            _ => unreachable!(),
        }
        test_seams::reset_close_attempts();
        let run = execute_process(&registry, dispatch, &mut spec, control);
        assert_eq!(run.result.cleanup, CleanupStatus::Complete, "{mode}");
        match mode {
            "cancel" => assert_eq!(run.result.outcome, ExecOutcome::Cancelled),
            "expired" => assert_eq!(run.result.outcome, ExecOutcome::TimedOut),
            _ => assert!(
                matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)),
                "{mode}: {:?}",
                run.result.outcome
            ),
        }
        assert_eq!(
            test_seams::global_close_attempts(),
            expected_closes,
            "{mode} exact close accounting"
        );
        assert!(test_seams::handle_was_closed(stdin_raw), "{mode} stdin closed");
        assert!(
            test_seams::handle_was_closed(stdout_write_raw),
            "{mode} stdout writer closed"
        );
        let mut available = 0u32;
        let peek = unsafe {
            PeekNamedPipe(
                stdout_read_raw,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut available,
                ptr::null_mut(),
            )
        };
        assert_eq!(peek, 0, "{mode} read end sees broken pipe");
        assert_eq!(unsafe { GetLastError() }, ERROR_BROKEN_PIPE, "{mode}");
        assert!(registry.status_for_dispatch(dispatch).is_none(), "{mode}");
        assert!(registry.outstanding().is_empty(), "{mode}");
        let _ = stdout_read.close();
    }
}

#[test]
fn prelaunch_panic_before_arming_closes_setup_and_rolls_back() {
    let _fixture = fixture_guard();
    let exe = helper_exe();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("prelaunch-panic");
    let (stdin_read, stdin_write) = create_pipe_pair();
    let _ = stdin_write.close();
    let (stdout_read, stdout_write) = create_pipe_pair();
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &["marker_run".to_string(), "unused".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        WindowsChildStdio::new(stdin_read, stdout_write),
    );
    let stdin_raw = spec.stdio.as_ref().unwrap().stdin_raw().expect("stdin raw");
    let stdout_write_raw = spec.stdio.as_ref().unwrap().stdout_raw().expect("stdout raw");
    let stdout_read_raw = stdout_read.raw().expect("stdout read raw");
    test_seams::reset_close_attempts();
    test_seams::arm_panic_before_arming();
    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    }));
    let payload = panic.expect_err("pre-arming seam must unwind");
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .unwrap_or_else(|| payload.downcast_ref::<String>().map(String::as_str).unwrap());
    assert!(message.contains("before arming"), "{message}");
    assert_eq!(test_seams::global_close_attempts(), 3);
    assert!(test_seams::handle_was_closed(stdin_raw));
    assert!(test_seams::handle_was_closed(stdout_write_raw));
    let mut available = 0u32;
    let peek = unsafe {
        PeekNamedPipe(
            stdout_read_raw,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            &mut available,
            ptr::null_mut(),
        )
    };
    assert_eq!(peek, 0);
    assert_eq!(unsafe { GetLastError() }, ERROR_BROKEN_PIPE);
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.outstanding().is_empty());
    let _ = stdout_read.close();
}

#[test]
fn prelaunch_setup_ownership_transfers_once_into_armed_lease() {
    let _fixture = fixture_guard();
    let job = create_private_job().expect("private setup job");
    let job_raw = job.raw().expect("job raw");
    let stdio = test_child_stdio();
    let stdin_raw = stdio.stdin_raw().expect("stdin raw");
    let stdout_raw = stdio.stdout_raw().expect("stdout raw");
    let mut slot = Some(stdio);
    let mut setup = PrelaunchSetup::new(&mut slot);
    setup.install_job(job);
    let (job, stdio) = setup.take_armed_setup();
    assert!(setup.job.is_none() && setup.stdio.is_none());
    test_seams::reset_close_attempts();
    assert_eq!(test_seams::global_close_attempts(), 0);
    drop(setup);
    assert_eq!(test_seams::global_close_attempts(), 0);
    assert!(handle_is_open(job_raw));
    assert!(handle_is_open(stdin_raw));
    assert!(handle_is_open(stdout_raw));

    let lease = WindowsLease::with_setup(job, stdio);
    assert_eq!(lease.job_raw(), Some(job_raw));
    assert_eq!(lease.child_stdin_raw(), Some(stdin_raw));
    assert_eq!(lease.child_stdout_raw(), Some(stdout_raw));
    assert_eq!(test_seams::global_close_attempts(), 0);
    drop(lease);
    assert_eq!(test_seams::global_close_attempts(), 0);
    assert!(handle_is_open(job_raw));
    assert!(handle_is_open(stdin_raw));
    assert!(handle_is_open(stdout_raw));
    close_manual(job_raw);
    close_manual(stdin_raw);
    close_manual(stdout_raw);
    assert_eq!(test_seams::global_close_attempts(), 3);
}

#[test]
fn early_exit_setup_close_failure_does_not_report_complete() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let control = ExecControl::new();
    control.cancel();
    let dir = temp_dir("early-close-failure");
    let exe = helper_exe();
    let stdio = test_child_stdio();
    let raw_stdout = stdio.stdout_raw().expect("stdout raw");
    protect_handle(raw_stdout, true);
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &["exit".to_string(), "0".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        stdio,
    );
    let run = execute_process(&registry, dispatch, &mut spec, control);
    assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
    assert!(
        matches!(run.result.cleanup, CleanupStatus::Failed(_)),
        "setup disposal failure must not report Complete: {:?}",
        run.result.cleanup
    );
    assert!(handle_is_open(raw_stdout));
    protect_handle(raw_stdout, false);
    assert_eq!(spec.stdio.as_mut().unwrap().dispose_in_place(), None);
}

#[test]
fn native_creation_failure_with_protected_setup_retains_custody_and_fails_cleanup() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("creation-close-failure");
    let exe = helper_exe();
    let stdio = test_child_stdio();
    let raw_stdout = stdio.stdout_raw().expect("stdout raw");
    protect_handle(raw_stdout, true);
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
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
    assert!(
        matches!(run.result.cleanup, CleanupStatus::Failed(_)),
        "native creation failure with residual setup must not report Complete"
    );
    let custody_id = run
        .result
        .custody_id
        .expect("residual setup custody token");
    let report = registry.status(custody_id).expect("residual report");
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert!(handle_is_open(raw_stdout));
    let abandoned = registry.abandon(custody_id).expect("recorded abandonment");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(handle_is_open(raw_stdout));
    protect_handle(raw_stdout, false);
    close_manual(raw_stdout);
}

#[test]
fn restrictive_parent_job_refuses_creation_in_isolated_process() {
    let _fixture = fixture_guard();
    let exe = std::env::current_exe().expect("test executable");
    let mut child = Command::new(exe)
        .arg("--exact")
        .arg("exec::windows::tests::restrictive_parent_helper_body")
        .arg("--nocapture")
        .env("GEV_SE2B1B_RESTRICTIVE_PARENT_JOB", "1")
        .spawn()
        .expect("spawn isolated restrictive-parent helper");
    let deadline = Instant::now() + Duration::from_secs(8);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll restrictive helper") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("restrictive-parent helper did not finish within watchdog");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(status.success(), "isolated restrictive-parent test failed");
}

#[test]
fn admission_refusal_returns_caller_owned_setup_residual() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("admission-refusal-residual");
    let exe = helper_exe();
    let (stdin_read, stdin_write) = create_pipe_pair();
    let _ = stdin_write.close();
    let (stdout_read, stdout_write) = create_pipe_pair();
    let stdin_raw = stdin_read.raw().expect("stdin raw");
    let stdout_raw = stdout_write.raw().expect("stdout raw");
    let stdout_read_raw = stdout_read.raw().expect("stdout read raw");
    protect_handle(stdout_raw, true);
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &["exit".to_string(), "0".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        WindowsChildStdio::new(stdin_read, stdout_write),
    );
    let _ = registry.shutdown(Duration::ZERO);
    test_seams::reset_close_attempts();
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
    assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
    assert!(run.result.custody_id.is_none());
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.outstanding().is_empty());
    assert!(test_seams::handle_was_closed(stdin_raw));
    assert!(handle_is_open(stdout_raw));
    let alive = unsafe {
        PeekNamedPipe(
            stdout_read_raw,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    } != 0;
    assert!(alive, "writer remained functional behind protected handle");
    let residual = spec.stdio.as_mut().expect("caller retains refused setup");
    assert_eq!(residual.stdout_raw(), Some(stdout_raw));
    protect_handle(stdout_raw, false);
    assert_eq!(residual.dispose_in_place(), None);
    assert!(!residual.has_residual_handles());
    assert!(test_seams::handle_was_closed(stdout_raw));
    let peek = unsafe {
        PeekNamedPipe(
            stdout_read_raw,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    assert_eq!(peek, 0);
    assert_eq!(unsafe { GetLastError() }, ERROR_BROKEN_PIPE);
    let _ = stdout_read.close();
}

#[test]
fn setup_failure_after_reservation_deposits_residual_custody() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("setup-reservation-residual");
    let exe = helper_exe();
    let (stdin_read, stdin_write) = create_pipe_pair();
    let _ = stdin_write.close();
    let (stdout_read, stdout_write) = create_pipe_pair();
    let stdout_raw = stdout_write.raw().expect("stdout raw");
    let stdout_read_raw = stdout_read.raw().expect("stdout read raw");
    protect_handle(stdout_raw, true);
    test_seams::arm_capture_setup_job();
    test_seams::arm_attribute_list_failure(5);
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &["exit".to_string(), "0".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        WindowsChildStdio::new(stdin_read, stdout_write),
    );
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    let job_raw = test_seams::setup_job_raw().expect("setup job captured") as HANDLE;
    assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
    assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
    let custody_id = run
        .result
        .custody_id
        .expect("admitted reservation retained residual custody");
    let report = registry.status(custody_id).expect("residual report");
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert!(test_seams::handle_was_closed(job_raw));
    assert!(handle_is_open(stdout_raw));
    let peek = unsafe {
        PeekNamedPipe(
            stdout_read_raw,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    assert_ne!(peek, 0);
    protect_handle(stdout_raw, false);
    let abandoned = registry.abandon(custody_id).expect("recorded abandonment");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(test_seams::handle_was_closed(stdout_raw));
    let _ = stdout_read.close();
}

#[test]
fn job_configuration_failure_with_rejected_disposal_retains_job() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("job-config-residual");
    let exe = helper_exe();
    test_seams::arm_capture_setup_job();
    test_seams::arm_protect_next_setup_job();
    test_seams::arm_job_configuration_failure(5);
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &["exit".to_string(), "0".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        test_child_stdio(),
    );
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    let job_raw = test_seams::setup_job_raw().expect("setup job captured") as HANDLE;
    let outcome = match &run.result.outcome {
        ExecOutcome::SpawnFailed(reason) => reason,
        other => panic!("expected SpawnFailed, got {other:?}"),
    };
    assert!(outcome.contains("configuration failed"), "{outcome}");
    assert!(outcome.contains("cleanup failed"), "{outcome}");
    assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
    let custody_id = run
        .result
        .custody_id
        .expect("reservation retained rejected job disposal");
    let report = registry.status(custody_id).expect("residual report");
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert!(handle_is_open(job_raw));
    protect_handle(job_raw, false);
    let abandoned = registry.abandon(custody_id).expect("recorded abandonment");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(test_seams::handle_was_closed(job_raw));
}

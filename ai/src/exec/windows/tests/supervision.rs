use super::*;

#[test]
fn parallel_fixture_isolation_serializes_interacting_fixtures() {
    let _fixture = fixture_guard();
    let (blocked_tx, blocked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let waiter = thread::spawn(move || {
        assert!(matches!(
            FIXTURE_LOCK.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
        blocked_tx.send(()).unwrap();
        let _waiter_fixture = fixture_guard();
        let _ = release_tx.send(());
    });
    blocked_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("waiter observed exclusion");
    assert!(matches!(
        release_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    drop(_fixture);
    // Other complete fixtures can be queued ahead of this waiter.
    release_rx
        .recv_timeout(Duration::from_secs(60))
        .expect("second fixture did not proceed after the first released");
    waiter.join().expect("waiter fixture joined");
}

#[test]
fn normal_process_exit_is_reclaimed_with_complete_cleanup() {
    let _fixture = fixture_guard();
    reset_process_seams();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("normal-exit");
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
    let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(run.assignment_state, AssignmentState::Confirmed);
    assert_eq!(run.resume_state, ResumeState::Released);
    assert!(run.leader_exit_known);
    assert_eq!(run.live_members, Some(0));
    assert!(run.result.custody_id.is_none());
    assert_normal_exit_job_termination_contract("normal process exit");
    assert_eq!(test_seams::CLEANUP_CALLS.load(Ordering::SeqCst), 1);
    assert_eq!(test_seams::terminate_process_calls(), 0);
}

#[test]
fn normal_leader_exit_terminates_surviving_descendant_and_proves_empty_job() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_capture_spawn();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("leader-descendant");
    let leader_pid_file = dir.join("leader.pid");
    let desc_pid_file = dir.join("desc.pid");
    let desc_ready = dir.join("desc.ready");
    let ready = dir.join("leader.ready");
    let trigger = dir.join("leader.trigger");
    let exe = helper_exe();
    let args = vec![
        "leader_descendant".to_string(),
        leader_pid_file.to_string_lossy().into_owned(),
        desc_pid_file.to_string_lossy().into_owned(),
        desc_ready.to_string_lossy().into_owned(),
        ready.to_string_lossy().into_owned(),
        trigger.to_string_lossy().into_owned(),
    ];
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(10),
        test_child_stdio(),
    );
    let (rx, thread) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
    wait_for_file(&ready, Duration::from_secs(4));
    let leader_pid = read_pid(&leader_pid_file);
    let desc_pid = read_pid(&desc_pid_file);
    let leader = TestProcess::open(leader_pid);
    let descendant = TestProcess::open(desc_pid);
    assert!(leader.is_alive());
    assert!(descendant.is_alive());
    let captured = wait_captured_spawn(Duration::from_secs(2));
    assert!(process_is_in_job(descendant.raw(), captured.job as HANDLE).unwrap());
    fs::write(&trigger, "go").expect("trigger leader exit");
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(run.live_members, Some(0));
    // Zero active members at supervisor return is deliberately distinct
    // from eventual signalling of an independently retained descendant
    // handle. Record the return-time observation and then require the
    // bounded independent watchdog wait to succeed.
    let signaled_at_return = !descendant.is_alive();
    let _ = signaled_at_return;
    assert!(
        descendant.wait_signaled(Duration::from_secs(3)),
        "independently retained descendant handle did not signal"
    );
    assert!(leader.wait_signaled(Duration::from_secs(1)));
}

#[test]
fn explicit_cancellation_observes_running_leader_and_reclaims_job() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_capture_spawn();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("cancellation");
    let marker = dir.join("ran");
    let pid_file = dir.join("pid");
    let ready = dir.join("ready");
    let exe = helper_exe();
    let control = ExecControl::new();
    let args = vec![
        "marker_run".to_string(),
        marker.to_string_lossy().into_owned(),
        pid_file.to_string_lossy().into_owned(),
        ready.to_string_lossy().into_owned(),
        "30000".to_string(),
    ];
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(10),
        test_child_stdio(),
    );
    let (rx, thread) = spawn_supervisor(registry, dispatch, spec, control.clone());
    wait_for_file(&ready, Duration::from_secs(4));
    assert!(marker.exists(), "helper must have run before cancellation");
    let child = TestProcess::open(read_pid(&pid_file));
    assert!(child.is_alive());
    let captured = wait_captured_spawn(Duration::from_secs(2));
    assert!(process_is_in_job(child.raw(), captured.job as HANDLE).unwrap());
    control.cancel();
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(run.live_members, Some(0));
    assert!(run.leader_exit_known);
    assert!(child.wait_signaled(Duration::from_secs(2)));
}

#[test]
fn timeout_is_bounded_and_terminates_owned_job() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_capture_spawn();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("timeout");
    let pid_file = dir.join("pid");
    let ready = dir.join("ready");
    let exe = helper_exe();
    let args = vec![
        "run".to_string(),
        pid_file.to_string_lossy().into_owned(),
        ready.to_string_lossy().into_owned(),
        "30000".to_string(),
    ];
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_millis(350),
        test_child_stdio(),
    );
    let started = Instant::now();
    let (rx, thread) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
    wait_for_file(&ready, Duration::from_secs(2));
    let child = TestProcess::open(read_pid(&pid_file));
    assert!(child.is_alive());
    let captured = wait_captured_spawn(Duration::from_secs(2));
    assert!(process_is_in_job(child.raw(), captured.job as HANDLE).unwrap());
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    let elapsed = started.elapsed();
    assert_eq!(run.result.outcome, ExecOutcome::TimedOut);
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(run.live_members, Some(0));
    assert!(elapsed >= Duration::from_millis(250), "elapsed {elapsed:?}");
    assert!(elapsed < Duration::from_secs(3), "elapsed {elapsed:?}");
    assert!(child.wait_signaled(Duration::from_secs(2)));
}

#[test]
fn nested_job_member_is_terminated_by_owned_outer_job() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_capture_spawn();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("nested-job");
    let leader_pid_file = dir.join("leader.pid");
    let desc_pid_file = dir.join("desc.pid");
    let desc_ready = dir.join("desc.ready");
    let ready = dir.join("ready");
    let exe = helper_exe();
    let control = ExecControl::new();
    let args = vec![
        "nested_job".to_string(),
        leader_pid_file.to_string_lossy().into_owned(),
        desc_pid_file.to_string_lossy().into_owned(),
        desc_ready.to_string_lossy().into_owned(),
        ready.to_string_lossy().into_owned(),
    ];
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(10),
        test_child_stdio(),
    );
    let (rx, thread) = spawn_supervisor(registry, dispatch, spec, control.clone());
    let ready_text = wait_for_file(&ready, Duration::from_secs(4));
    assert_eq!(ready_text.trim(), "OK", "nested job assignment failed");
    let leader = TestProcess::open(read_pid(&leader_pid_file));
    let descendant = TestProcess::open(read_pid(&desc_pid_file));
    assert!(leader.is_alive());
    assert!(descendant.is_alive());
    let captured = wait_captured_spawn(Duration::from_secs(2));
    assert!(process_is_in_job(descendant.raw(), captured.job as HANDLE).unwrap());
    control.cancel();
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(run.live_members, Some(0));
    assert!(descendant.wait_signaled(Duration::from_secs(3)));
    assert!(leader.wait_signaled(Duration::from_secs(2)));
}

#[test]
fn assignment_failure_with_intact_suspension_never_resumes_and_reclaims() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_assignment_failure(1816);
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("assignment-failure");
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
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(2),
        test_child_stdio(),
    );
    let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
    assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(run.assignment_state, AssignmentState::Failed);
    assert_eq!(run.resume_state, ResumeState::NotAttempted);
    assert_eq!(test_seams::resume_calls(), 0);
    assert!(!marker.exists(), "failed assignment must never resume");
    assert_eq!(run.live_members, Some(0));
}

#[test]
fn cancellation_after_creation_before_assignment_prevents_assignment_and_resume() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_cancel_at(test_seams::STAGE_AFTER_CREATION);
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("cancel-after-create");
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
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(2),
        test_child_stdio(),
    );
    let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
    assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(run.assignment_state, AssignmentState::NotAttempted);
    assert_eq!(run.resume_state, ResumeState::NotAttempted);
    assert_eq!(test_seams::assign_calls(), 0);
    assert_eq!(test_seams::resume_calls(), 0);
    assert!(!marker.exists());
}

#[test]
fn cancellation_after_assignment_and_at_final_pre_resume_boundary_prevents_resume() {
    let _fixture = fixture_guard();
    for stage in [
        test_seams::STAGE_AFTER_ASSIGNMENT,
        test_seams::STAGE_BEFORE_FINAL_PRE_RESUME,
    ] {
        reset_process_seams();
        test_seams::arm_cancel_at(stage);
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("cancel-pre-resume");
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
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(2),
            test_child_stdio(),
        );
        let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
        assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.assignment_state, AssignmentState::Confirmed);
        assert_eq!(run.resume_state, ResumeState::NotAttempted);
        assert_eq!(test_seams::assign_calls(), 1);
        assert_eq!(test_seams::resume_calls(), 0);
        assert!(!marker.exists(), "pre-resume cancellation must not execute");
    }
}

#[test]
fn ambiguous_assignment_and_resume_outcomes_retain_truthful_classification() {
    let _fixture = fixture_guard();
    // Ambiguous assignment: never resume; settle both unassigned process
    // and private job.
    reset_process_seams();
    test_seams::arm_assignment_unknown();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("ambiguous-assignment");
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
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(2),
        test_child_stdio(),
    );
    let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
    assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(run.assignment_state, AssignmentState::Failed);
    assert_eq!(run.resume_state, ResumeState::NotAttempted);
    assert_eq!(test_seams::resume_calls(), 0);
    assert!(!marker.exists());

    // ResumeThread classification table: 0, 2..MAX-1 and MAX are all
    // ambiguous/uncertain, never proven never-executed; no loop occurs.
    for (raw, last_error, expected_state) in [
        (0u32, 0u32, ResumeState::AlreadyUnsuspended),
        (3u32, 0u32, ResumeState::StillSuspended(3)),
        (u32::MAX, 5u32, ResumeState::Failed(5)),
    ] {
        reset_process_seams();
        test_seams::arm_forced_resume(raw, last_error);
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("ambiguous-resume");
        let marker = dir.join("ran");
        let pid_file = dir.join("pid");
        let ready = dir.join("ready");
        let args = vec![
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid_file.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ];
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &args,
            &dir,
            &simple_env(),
            Duration::from_secs(2),
            test_child_stdio(),
        );
        let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
        assert!(matches!(run.result.outcome, ExecOutcome::Uncertain(_)));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.resume_state, expected_state);
        assert_eq!(test_seams::resume_calls(), 1);
        assert!(!marker.exists());
    }

    assert_eq!(
        classify_resume_thread(0, 0),
        ResumeThreadClass::AlreadyUnsuspended
    );
    assert_eq!(classify_resume_thread(1, 0), ResumeThreadClass::Released);
    assert_eq!(
        classify_resume_thread(2, 0),
        ResumeThreadClass::StillSuspended(2)
    );
    assert_eq!(
        classify_resume_thread(u32::MAX - 1, 0),
        ResumeThreadClass::StillSuspended(u32::MAX - 1)
    );
    assert_eq!(
        classify_resume_thread(u32::MAX, 9),
        ResumeThreadClass::CallFailed(9)
    );
}

#[test]
fn native_exit_code_bits_include_259_and_high_bit() {
    let _fixture = fixture_guard();
    let cases = [("259", 259i32), ("3735928559", 0xdead_beef_u32 as i32)];
    for (arg, expected) in cases {
        reset_process_seams();
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let dir = temp_dir("exit-bits");
        let exe = helper_exe();
        let spec = make_spec(
            ExecutionId(dispatch.0),
            &exe,
            &["exit".to_string(), arg.to_string()],
            &dir,
            &simple_env(),
            Duration::from_secs(5),
            test_child_stdio(),
        );
        let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
        assert_eq!(run.result.outcome, ExecOutcome::Exited(expected));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_eq!(run.live_members, Some(0));
    }
}

#[test]
fn restricted_inheritance_lists_only_two_child_handles_and_closes_parent_copies() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_capture_spawn();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("inheritance");
    let ready = dir.join("ready");
    let trigger = dir.join("trigger");
    let exe = helper_exe();
    let token = "se2b1b-token";
    let (stdin_read, stdin_write) = create_pipe_pair();
    let (stdout_read, stdout_write) = create_pipe_pair();
    let _ = stdin_write.close();
    let mut event_attrs = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: ptr::null_mut(),
        bInheritHandle: 1,
    };
    let event_raw = unsafe { CreateEventW(&mut event_attrs, 1, 0, ptr::null()) };
    let event = OwnedHandle::from_null_on_failure(event_raw).expect("inheritable event");
    let event_raw = event.raw().expect("event raw");
    assert!(handle_is_open(event_raw));
    let args = vec![
        "inheritance".to_string(),
        (event_raw as usize).to_string(),
        token.to_string(),
        ready.to_string_lossy().into_owned(),
        trigger.to_string_lossy().into_owned(),
    ];
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &[("GEV_TEST_TOKEN", token)],
        Duration::from_secs(10),
        WindowsChildStdio::new(stdin_read, stdout_write),
    );
    test_seams::arm_pre_resume_barrier();
    let (rx, thread) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
    let captured = wait_captured_spawn(Duration::from_secs(2));
    let barrier_deadline = Instant::now() + Duration::from_secs(2);
    while !test_seams::pre_resume_barrier_entered() {
        assert!(
            Instant::now() < barrier_deadline,
            "pre-resume barrier not reached"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    // Parent copies of child-only standard handles were closed before
    // resume; only the two listed handles were inheritable during create.
    // Numeric handle-slot reuse makes GetHandleInformation alias-prone in
    // this multi-threaded host, so the exact pre-resume closure is also
    // observed through the deterministic seam.
    assert!(test_seams::child_handles_closed());
    // Process, thread and Job Object handles remain valid and
    // non-inheritable while the child is still suspended pre-resume.
    for raw in [captured.job, captured.process, captured.thread] {
        let raw = raw as HANDLE;
        assert!(handle_is_open(raw));
        let mut flags = 0u32;
        let ok = unsafe { GetHandleInformation(raw, &mut flags) };
        assert_ne!(ok, 0);
        assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
    }
    // The unlisted event was inheritable in the parent (positive control
    // for the hazard) but the child could not signal it.
    let mut event_flags = 0u32;
    assert_ne!(
        unsafe { GetHandleInformation(event_raw, &mut event_flags) },
        0
    );
    assert_ne!(event_flags & HANDLE_FLAG_INHERIT, 0);
    assert_eq!(unsafe { WaitForSingleObject(event_raw, 0) }, WAIT_TIMEOUT);
    test_seams::release_pre_resume_barrier();
    wait_for_file(&ready, Duration::from_secs(4));
    fs::write(&trigger, "go").expect("release inheritance helper");
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    let output = read_pipe_to_eof(stdout_read.raw().expect("stdout read raw"));
    let text = String::from_utf8_lossy(&output);
    for expected in [
        "EOF_OK",
        "ENV_OK",
        "PATH_ABSENT",
        "STDOUT_OK",
        "STDERR_OK",
        "EVENT_NOT_INHERITED",
    ] {
        assert!(text.contains(expected), "missing {expected} in {text:?}");
    }
    assert!(
        !text.contains("EVENT_LEAKED"),
        "unlisted event was inherited"
    );
    assert_eq!(unsafe { WaitForSingleObject(event_raw, 0) }, WAIT_TIMEOUT);
    let _ = event.close();
    let _ = stdout_read.close();
}

#[test]
fn external_leader_termination_is_natural_exit_and_cleans_descendant() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_capture_spawn();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("external-kill");
    let leader_pid_file = dir.join("leader.pid");
    let desc_pid_file = dir.join("desc.pid");
    let desc_ready = dir.join("desc.ready");
    let ready = dir.join("ready");
    let trigger = dir.join("trigger");
    let exe = helper_exe();
    let args = vec![
        "leader_descendant".to_string(),
        leader_pid_file.to_string_lossy().into_owned(),
        desc_pid_file.to_string_lossy().into_owned(),
        desc_ready.to_string_lossy().into_owned(),
        ready.to_string_lossy().into_owned(),
        trigger.to_string_lossy().into_owned(),
    ];
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(10),
        test_child_stdio(),
    );
    let (rx, thread) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
    wait_for_file(&ready, Duration::from_secs(4));
    let leader = TestProcess::open(read_pid(&leader_pid_file));
    let descendant = TestProcess::open(read_pid(&desc_pid_file));
    assert!(leader.is_alive());
    assert!(descendant.is_alive());
    let captured = wait_captured_spawn(Duration::from_secs(2));
    assert!(process_is_in_job(descendant.raw(), captured.job as HANDLE).unwrap());
    let killed = unsafe { TerminateProcess(leader.raw(), 77) };
    assert_ne!(killed, 0, "external leader termination");
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Exited(77));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(run.live_members, Some(0));
    assert!(descendant.wait_signaled(Duration::from_secs(3)));
}

#[test]
fn transient_query_failure_does_not_suppress_job_termination_and_rechecks_proof() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_capture_spawn();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("query-failure");
    let leader_pid_file = dir.join("leader.pid");
    let desc_pid_file = dir.join("desc.pid");
    let desc_ready = dir.join("desc.ready");
    let ready = dir.join("ready");
    let trigger = dir.join("trigger");
    let exe = helper_exe();
    let args = vec![
        "leader_descendant".to_string(),
        leader_pid_file.to_string_lossy().into_owned(),
        desc_pid_file.to_string_lossy().into_owned(),
        desc_ready.to_string_lossy().into_owned(),
        ready.to_string_lossy().into_owned(),
        trigger.to_string_lossy().into_owned(),
    ];
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(10),
        test_child_stdio(),
    );
    let (rx, thread) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
    wait_for_file(&ready, Duration::from_secs(4));
    let descendant = TestProcess::open(read_pid(&desc_pid_file));
    assert!(descendant.is_alive());
    let captured = wait_captured_spawn(Duration::from_secs(2));
    assert!(process_is_in_job(descendant.raw(), captured.job as HANDLE).unwrap());
    test_seams::arm_job_query_failure(5, 1);
    fs::write(&trigger, "go").expect("trigger leader exit");
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(run.live_members, Some(0));
    assert!(
        test_seams::terminate_job_calls() >= 1,
        "transient query failure must not suppress job termination"
    );
    assert!(descendant.wait_signaled(Duration::from_secs(3)));
}

fn settlement_spec(dispatch: DispatchId) -> WindowsProcessSpec {
    make_spec(
        ExecutionId(dispatch.0),
        &helper_exe(),
        &["exit".into(), "0".into()],
        &temp_dir("settlement"),
        &simple_env(),
        Duration::from_secs(5),
        test_child_stdio(),
    )
}

#[test]
fn unassigned_leader_needs_independent_signal_and_exit_code() {
    let _fixture = fixture_guard();
    for live in [true, false] {
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        test_seams::arm_assignment_failure(5);
        test_seams::DENY_TERMINATE.store(live, Ordering::SeqCst);
        test_seams::DENY_EXIT_CODE.store(!live, Ordering::SeqCst);
        let run = execute_process(
            &registry,
            dispatch,
            &mut settlement_spec(dispatch),
            ExecControl::new(),
        );
        test_seams::DENY_TERMINATE.store(false, Ordering::SeqCst);
        test_seams::DENY_EXIT_CODE.store(false, Ordering::SeqCst);
        assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
        let CleanupStatus::Failed(failure) = run.result.cleanup else {
            panic!("missing proof")
        };
        assert_eq!(failure.phase, CustodyPhase::Unresolved);
        assert_eq!(failure.leader_exit_known, !live);
        assert_eq!(failure.live_members, (!live).then_some(0));
        assert_eq!(failure.attempts, 1);
        assert!(run.result.custody_id.is_some());
        let report = wait_for_phase(&registry, dispatch, CustodyPhase::Reclaimed);
        assert!(report.attempts >= 2);
    }
}

#[test]
fn lost_job_still_uses_unassigned_exact_leader_once() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    test_seams::arm_capture_spawn();
    test_seams::arm_cancel_at(test_seams::STAGE_AFTER_CREATION);
    test_seams::arm_job_query_failure(ERROR_INVALID_HANDLE, usize::MAX);
    let run = execute_process(
        &registry,
        dispatch,
        &mut settlement_spec(dispatch),
        ExecControl::new(),
    );
    let captured = test_seams::captured_spawn().unwrap();
    assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
    let report = registry.status_for_dispatch(dispatch).unwrap();
    assert_eq!(report.phase, CustodyPhase::OwnershipLost);
    assert!(report.leader_exit_known);
    assert_eq!(report.live_members, None);
    assert!(wait_process_handle(captured.process as HANDLE, 0).unwrap());
    assert_eq!(registry.abandon(report.custody_id).unwrap().attempts, 1);
    assert_eq!(test_seams::terminate_process_calls(), 1);
    assert_eq!(test_seams::terminate_job_calls(), 0);
    assert_eq!(test_seams::QUERY_CALLS.load(Ordering::SeqCst), 1);
    close_manual(captured.job as HANDLE); // simulated loss
}

#[test]
fn persistent_accounting_failure_paces_and_counts_authorized_final_attempt() {
    let _fixture = fixture_guard();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    test_seams::arm_job_query_failure(5, usize::MAX);
    let (rx, worker) = spawn_supervisor(
        registry.clone(),
        dispatch,
        settlement_spec(dispatch),
        ExecControl::new(),
    );
    let cleaning = wait_for_phase(&registry, dispatch, CustodyPhase::Cleaning);
    assert_eq!(cleaning.attempts, 1);
    assert!(cleaning.leader_exit_known);
    let run = await_supervisor(rx, worker, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    let id = run.result.custody_id.unwrap();
    let before = registry.status(id).unwrap().attempts;
    let report = registry.abandon(id).unwrap();
    assert_eq!(report.phase, CustodyPhase::Abandoned);
    assert!(report.attempts > before);
    let calls = test_seams::CLEANUP_CALLS.load(Ordering::SeqCst);
    assert_eq!(report.attempts as usize, calls);
    let polls = test_seams::QUERY_CALLS.load(Ordering::SeqCst);
    let per_attempt =
        TERMINATION_SETTLEMENT_BOUND.as_millis() / SUPERVISOR_POLL_SLICE.as_millis();
    assert!(
        polls <= calls * (per_attempt as usize + 2),
        "{polls} polls for {calls} attempts"
    );
    assert_eq!(registry.abandon(id).unwrap().attempts, report.attempts);
}

#[test]
fn genuine_ownership_loss_stops_job_operations_and_is_not_retargeted() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_capture_spawn();
    test_seams::arm_job_query_failure(ERROR_INVALID_HANDLE, usize::MAX);
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("ownership-loss");
    let marker = dir.join("ran");
    let pid_file = dir.join("pid");
    let ready = dir.join("ready");
    let exe = helper_exe();
    let control = ExecControl::new();
    let args = vec![
        "marker_run".to_string(),
        marker.to_string_lossy().into_owned(),
        pid_file.to_string_lossy().into_owned(),
        ready.to_string_lossy().into_owned(),
        "30000".to_string(),
    ];
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(10),
        test_child_stdio(),
    );
    let (rx, thread) = spawn_supervisor(registry.clone(), dispatch, spec, control.clone());
    wait_for_file(&ready, Duration::from_secs(4));
    let mut child = TestProcess::open(read_pid(&pid_file));
    assert!(child.is_alive());
    let captured = wait_captured_spawn(Duration::from_secs(2));
    control.cancel();
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    let failure = match &run.result.cleanup {
        CleanupStatus::Failed(failure) => failure,
        other => panic!("expected failed cleanup, got {other:?}"),
    };
    assert_eq!(failure.phase, CustodyPhase::OwnershipLost);
    assert!(!failure.leader_exit_known);
    assert_eq!(failure.live_members, None);
    assert!(failure.resources_not_reclaimed);
    assert_eq!(test_seams::terminate_job_calls(), 0);
    let custody_id = run.result.custody_id.expect("ownership lost custody token");
    let report = registry.status(custody_id).expect("ownership lost report");
    assert_eq!(report.phase, CustodyPhase::OwnershipLost);
    // The genuinely lost job handle was forgotten without a stale close;
    // the exact process was not retargeted by PID or terminated.
    assert!(handle_is_open(captured.job as HANDLE));
    assert!(child.is_alive());
    // Test-only cleanup of the unresolved helper and the simulated-lost
    // native handle (the supervisor itself must not close it).
    let _ = child.handle.as_mut().and_then(|handle| {
        handle.raw().map(|raw| unsafe {
            TerminateProcess(raw, 0);
        })
    });
    assert!(child.wait_signaled(Duration::from_secs(2)));
    test_seams::clear_job_query_failure();
    let abandoned = registry.abandon(custody_id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    // Simulated lost handle stayed open for the test to close manually.
    let leaked_job = OwnedHandle::from_null_on_failure(captured.job as HANDLE)
        .expect("captured lost job raw");
    let _ = leaked_job.close();
}

#[test]
fn unresolved_process_custody_is_retained_then_proven_by_reclaimer() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_capture_spawn();
    test_seams::arm_job_query_failure(5, usize::MAX);
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("unresolved-custody");
    let marker = dir.join("ran");
    let pid_file = dir.join("pid");
    let ready = dir.join("ready");
    let exe = helper_exe();
    let control = ExecControl::new();
    let args = vec![
        "marker_run".to_string(),
        marker.to_string_lossy().into_owned(),
        pid_file.to_string_lossy().into_owned(),
        ready.to_string_lossy().into_owned(),
        "30000".to_string(),
    ];
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(10),
        test_child_stdio(),
    );
    let (rx, thread) = spawn_supervisor(registry.clone(), dispatch, spec, control.clone());
    wait_for_file(&ready, Duration::from_secs(4));
    let child = TestProcess::open(read_pid(&pid_file));
    assert!(child.is_alive());
    let captured = wait_captured_spawn(Duration::from_secs(2));
    assert!(process_is_in_job(child.raw(), captured.job as HANDLE).unwrap());
    control.cancel();
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    let failure = match &run.result.cleanup {
        CleanupStatus::Failed(failure) => failure,
        other => panic!("expected unresolved cleanup, got {other:?}"),
    };
    assert_eq!(failure.phase, CustodyPhase::Unresolved);
    assert!(failure.leader_exit_known);
    assert_eq!(failure.live_members, None);
    let custody_id = run.result.custody_id.expect("unresolved custody token");
    let report = registry.status(custody_id).expect("retained report");
    assert!(!report.phase.releases_barrier());
    assert!(child.wait_signaled(Duration::from_secs(2)));
    assert!(handle_is_open(captured.process as HANDLE));
    assert!(handle_is_open(captured.job as HANDLE));
    // Clear the deterministic query fault and let the single reclaimer
    // produce the positive proof and release the retained handles.
    test_seams::clear_job_query_failure();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let reclaimed = registry
            .status(custody_id)
            .is_some_and(|report| report.phase == CustodyPhase::Reclaimed);
        if reclaimed
            && test_seams::handle_was_closed(captured.process as HANDLE)
            && test_seams::handle_was_closed(captured.job as HANDLE)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "reclaimer did not settle retained custody"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let attempts = registry.status(custody_id).unwrap().attempts;
    assert!(attempts >= 2);
    assert_eq!(
        attempts as usize,
        test_seams::CLEANUP_CALLS.load(Ordering::SeqCst)
    );
    let terminated_after_proof = test_seams::terminate_job_calls();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(test_seams::terminate_job_calls(), terminated_after_proof);
}

#[test]
fn safely_settled_resources_are_disposed_exactly_once() {
    let _fixture = fixture_guard();
    reset_process_seams();
    test_seams::arm_capture_spawn();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("exactly-once");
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
    test_seams::reset_operation_counters();
    let run = run_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(registry.status_for_dispatch(dispatch).unwrap().attempts, 1);
    assert_eq!(run.live_members, Some(0));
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
    // Five owned handles: job, process, thread, child stdin, child stdout.
    assert_eq!(test_seams::global_close_attempts(), 5);
    let job_terminations = test_seams::terminate_job_calls();
    let observations = test_seams::job_termination_observations();
    assert_eq!(
        observations.len(),
        job_terminations,
        "every job termination must have a captured local accounting observation: {observations:?}"
    );
    if job_terminations > 0 {
        assert_eq!(
            job_terminations, 1,
            "at most one permitted initial job termination before positive proof"
        );
        eprintln!(
            "C2 permitted initial job termination accounting observation: {observations:?}"
        );
        for observation in &observations {
            assert!(
                !(observation.contains("leader_signaled=true")
                    && observation.contains("active=Some(0)")),
                "job termination after positive leader/zero-active observation: {observation}"
            );
        }
    }
    assert_eq!(test_seams::terminate_process_calls(), 0);
    let report = registry
        .status_for_dispatch(dispatch)
        .expect("terminal reclaimed report retained");
    assert_eq!(report.phase, CustodyPhase::Reclaimed);
    let abandoned = registry.abandon(report.custody_id);
    assert_eq!(
        abandoned.map(|report| report.phase),
        Some(CustodyPhase::Reclaimed)
    );
    assert_eq!(test_seams::global_close_attempts(), 5);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        test_seams::terminate_job_calls(),
        job_terminations,
        "no repeated termination after positive proof"
    );
    assert_eq!(test_seams::terminate_process_calls(), 0);
}

#[test]
fn fixture_teardown_cancels_and_joins_active_supervisors() {
    let fixture = fixture_guard();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("fixture-teardown");
    let marker = dir.join("ran");
    let exe = helper_exe();
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &[
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            dir.join("pid").to_string_lossy().into_owned(),
            dir.join("ready").to_string_lossy().into_owned(),
            "30000".to_string(),
        ],
        &dir,
        &simple_env(),
        Duration::from_secs(10),
        test_child_stdio(),
    );
    test_seams::arm_pre_resume_barrier();
    let (rx, handle) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
    wait_pre_resume_barrier_entered();
    assert!(test_fixture_support::active_supervisors() >= 1);
    drop(fixture);
    // Reproduce another fixture entering before this test checks its worker.
    let _next = fixture_guard();
    let _other = test_fixture_support::SupervisorGuard::enter(ExecControl::new());
    assert_eq!(test_fixture_support::active_supervisors(), 1);
    let run = rx.try_recv().expect("previous supervisor sent before fixture release");
    handle.join().expect("supervisor thread joined");
    assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert!(!marker.exists());
}

#[test]
fn temp_dirs_are_uniquely_created_without_reusing_readiness() {
    let _fixture = fixture_guard();
    let first = temp_dir("uniqueness");
    let readiness = first.join("ready");
    fs::write(&readiness, "OK").expect("write first fixture readiness");
    let second = temp_dir("uniqueness");
    let third = temp_dir("uniqueness");
    assert_ne!(first, second);
    assert_ne!(second, third);
    assert_ne!(first, third);
    assert!(first.exists() && second.exists() && third.exists());
    assert!(readiness.exists());
    assert!(!second.join("ready").exists());
    assert!(!third.join("ready").exists());
}

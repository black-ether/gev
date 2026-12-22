use super::super::native::SystemCommitCounters;
use super::super::resources::{
    measure_and_admit, measure_system_commit, SystemCommitSnapshot, WindowsResourcePolicy,
    ACTIVE_PROCESS_LIMIT_CANDIDATE, CANDIDATE_RESOURCE_POLICY,
    COMMIT_ADMISSION_FLOOR_BYTES_CANDIDATE, JOB_COMMIT_CAP_BYTES_CANDIDATE,
};
use super::*;

const MIB: u64 = 1024 * 1024;

fn pages(bytes: u64, page_size: u64) -> u64 {
    bytes / page_size
}

fn snapshot_available(available: u64) -> SystemCommitSnapshot {
    let page_size = 4096;
    SystemCommitSnapshot::from_counters(SystemCommitCounters {
        commit_total_pages: 1024,
        commit_limit_pages: 1024 + pages(available, page_size),
        page_size,
    })
    .unwrap()
}

fn small_policy(floor: u64, cap: Option<u64>) -> WindowsResourcePolicy {
    WindowsResourcePolicy {
        active_process_limit: 3,
        commit_admission_floor: floor,
        job_commit_cap: cap,
    }
}

#[test]
fn snapshot_arithmetic_rejects_zero_page_size_inconsistent_counters_and_overflow() {
    let _fixture = fixture_guard();
    let zero = SystemCommitCounters {
        commit_total_pages: 1,
        commit_limit_pages: 2,
        page_size: 0,
    };
    assert!(SystemCommitSnapshot::from_counters(zero)
        .unwrap_err()
        .contains("zero page size"));

    let inverted = SystemCommitCounters {
        commit_total_pages: 3,
        commit_limit_pages: 2,
        page_size: 4096,
    };
    assert!(SystemCommitSnapshot::from_counters(inverted)
        .unwrap_err()
        .contains("inconsistent"));

    let total_overflow = SystemCommitCounters {
        commit_total_pages: u64::MAX,
        commit_limit_pages: u64::MAX,
        page_size: 4096,
    };
    assert!(SystemCommitSnapshot::from_counters(total_overflow)
        .unwrap_err()
        .contains("overflowed"));

    let limit_overflow = SystemCommitCounters {
        commit_total_pages: 1,
        commit_limit_pages: u64::MAX,
        page_size: 4096,
    };
    assert!(SystemCommitSnapshot::from_counters(limit_overflow)
        .unwrap_err()
        .contains("overflowed"));
}

#[test]
fn admission_floor_is_exact_and_refusals_name_headroom_and_floor() {
    let _fixture = fixture_guard();
    let floor = 10 * 4096;
    let policy = small_policy(floor, None);

    let below = snapshot_available(floor - 4096);
    let error = policy.size(below).unwrap_err();
    assert!(error.contains(&below.available_commit_bytes.to_string()));
    assert!(error.contains(&floor.to_string()));
    assert!(error.contains("below the admission floor"));
    assert!(error.contains("execution refused before spawn"));

    let admitted = policy.size(snapshot_available(floor)).unwrap();
    assert_eq!(admitted.snapshot.available_commit_bytes, floor);
    assert_eq!(admitted.limits.job_commit_limit, floor / 2);
    assert_eq!(admitted.limits.active_process_limit, 3);
}

#[test]
fn ceiling_is_half_available_with_optional_cap_and_no_lower_clamp() {
    let _fixture = fixture_guard();
    let one_gib = 1024 * MIB;
    let snapshot = snapshot_available(one_gib);
    let at_floor = small_policy(one_gib, Some(16 * 1024 * MIB))
        .size(snapshot)
        .unwrap();
    assert_eq!(at_floor.limits.job_commit_limit, 512 * MIB);

    let snapshot_40_gib = snapshot_available(40 * 1024 * MIB);
    let capped = small_policy(one_gib, Some(16 * 1024 * MIB))
        .size(snapshot_40_gib)
        .unwrap();
    let uncapped = small_policy(one_gib, None)
        .size(snapshot_40_gib)
        .unwrap();
    assert_eq!(capped.limits.job_commit_limit, 16 * 1024 * MIB);
    assert_eq!(uncapped.limits.job_commit_limit, 20 * 1024 * MIB);
    assert_eq!(capped.snapshot, uncapped.snapshot);

    let snapshot_2_gib = snapshot_available(2 * 1024 * MIB);
    let capped = small_policy(one_gib, Some(16 * 1024 * MIB))
        .size(snapshot_2_gib)
        .unwrap();
    let uncapped = small_policy(one_gib, None)
        .size(snapshot_2_gib)
        .unwrap();
    assert_eq!(capped.limits.job_commit_limit, 1024 * MIB);
    assert_eq!(capped.limits.job_commit_limit, uncapped.limits.job_commit_limit);
}

#[test]
fn odd_page_ceiling_keeps_exact_submitted_bytes_before_os_page_granularity() {
    let _fixture = fixture_guard();
    let page_size = 4096u64;
    let available_pages = 262_145u64;
    let available = available_pages * page_size;
    let plan = small_policy(1, None)
        .size(snapshot_available(available))
        .unwrap();
    assert_eq!(plan.snapshot.available_commit_bytes, available);
    assert_eq!(plan.limits.job_commit_limit, available / 2);
    assert_eq!(plan.limits.job_commit_limit, 536_872_960);
    assert_eq!(plan.limits.job_commit_limit % page_size, 2048);
}

#[test]
fn invalid_policy_values_and_unusable_ceiling_fail_closed() {
    let _fixture = fixture_guard();
    let snapshot = snapshot_available(4096);
    assert!(small_policy(0, None)
        .size(snapshot)
        .unwrap_err()
        .contains("zero commit admission floor"));
    let no_processes = WindowsResourcePolicy {
        active_process_limit: 0,
        commit_admission_floor: 1,
        job_commit_cap: None,
    };
    assert!(no_processes
        .size(snapshot)
        .unwrap_err()
        .contains("zero active-process limit"));
    assert!(small_policy(1, Some(0))
        .size(snapshot)
        .unwrap_err()
        .contains("zero job commit cap"));
    let one_byte = SystemCommitSnapshot {
        page_size: 4096,
        commit_total_bytes: 0,
        commit_limit_bytes: 1,
        available_commit_bytes: 1,
    };
    let unusable = small_policy(1, None).size(one_byte).unwrap_err();
    assert!(unusable.contains("unusable zero job commit ceiling"));
}

#[test]
fn query_failure_preserves_win32_error_and_never_substitutes_a_value() {
    let _fixture = fixture_guard();
    test_seams::arm_measurement_failure(1234);
    let error = measure_and_admit(&small_policy(1, None)).unwrap_err();
    assert!(error.contains("Win32 error 1234"), "{error}");
    assert!(error.contains("execution refused before spawn"));
    assert_eq!(test_seams::measurement_calls(), 1);
}

fn marker_spec(
    dispatch: DispatchId,
    dir: &Path,
    marker: &Path,
    pid: &Path,
    ready: &Path,
) -> WindowsProcessSpec {
    make_spec(
        ExecutionId(dispatch.0),
        &helper_exe(),
        &[
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "30000".to_string(),
        ],
        dir,
        &simple_env(),
        Duration::from_secs(5),
        test_child_stdio(),
    )
}

#[test]
fn admission_refusal_and_measurement_failure_precede_reservation_job_and_process() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dir = temp_dir("resources-failure");
    let exe = helper_exe();
    let marker = dir.join("ran");
    let pid = dir.join("pid");
    let ready = dir.join("ready");

    // Injected exact-measurement failure: no reservation, job, process or
    // custody charge; caller-owned supplied stdio is closed once.
    let dispatch = fresh_dispatch();
    let mut spec = marker_spec(dispatch, &dir, &marker, &pid, &ready);
    test_seams::arm_measurement_failure(1234);
    test_seams::reset_close_attempts();
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    let reason = match &run.result.outcome {
        ExecOutcome::SpawnFailed(reason) => reason,
        other => panic!("expected measurement refusal, got {other:?}"),
    };
    assert!(reason.contains("Win32 error 1234"), "{reason}");
    assert!(reason.contains("execution refused before spawn"), "{reason}");
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert!(run.result.custody_id.is_none());
    assert_eq!(test_seams::measurement_calls(), 1);
    assert_eq!(test_seams::global_close_attempts(), 2);
    assert_eq!(test_seams::assign_calls(), 0);
    assert_eq!(test_seams::resume_calls(), 0);
    assert_eq!(test_seams::QUERY_CALLS.load(Ordering::SeqCst), 0);
    assert!(test_seams::setup_job_raw().is_none());
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.outstanding().is_empty());
    assert!(registry.resources().is_empty());
    assert!(!marker.exists(), "refused dispatch must not create a process");

    // Below-floor admission from one synthetic snapshot: no native job or
    // process is created and the measured headroom and floor are named.
    test_seams::reset_operation_counters();
    test_seams::arm_resource_policy(WindowsResourcePolicy {
        active_process_limit: 256,
        commit_admission_floor: 8192,
        job_commit_cap: None,
    });
    test_seams::arm_measurement_snapshot(SystemCommitCounters {
        commit_total_pages: 1,
        commit_limit_pages: 2,
        page_size: 4096,
    });
    let dispatch = fresh_dispatch();
    let mut spec = marker_spec(dispatch, &dir, &marker, &pid, &ready);
    test_seams::reset_close_attempts();
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    let reason = match &run.result.outcome {
        ExecOutcome::SpawnFailed(reason) => reason,
        other => panic!("expected admission refusal, got {other:?}"),
    };
    assert!(reason.contains("4096"), "{reason}");
    assert!(reason.contains("8192"), "{reason}");
    assert!(reason.contains("below the admission floor"), "{reason}");
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert!(run.result.custody_id.is_none());
    assert_eq!(test_seams::measurement_calls(), 1);
    assert_eq!(test_seams::global_close_attempts(), 2);
    assert_eq!(test_seams::assign_calls(), 0);
    assert_eq!(test_seams::resume_calls(), 0);
    assert_eq!(test_seams::QUERY_CALLS.load(Ordering::SeqCst), 0);
    assert!(test_seams::setup_job_raw().is_none());
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.resources().is_empty());
    assert!(!marker.exists());

    // Cancellation and request validation keep precedence over measurement:
    // neither measures nor consumes the armed failure.
    test_seams::reset_operation_counters();
    test_seams::arm_resource_policy(CANDIDATE_RESOURCE_POLICY);
    test_seams::arm_measurement_failure(99);
    let dispatch = fresh_dispatch();
    let control = ExecControl::new();
    control.cancel();
    let mut spec = marker_spec(dispatch, &dir, &marker, &pid, &ready);
    test_seams::reset_close_attempts();
    let run = execute_process(&registry, dispatch, &mut spec, control);
    assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
    assert_eq!(test_seams::measurement_calls(), 0);
    assert_eq!(test_seams::global_close_attempts(), 2);
    assert_eq!(test_seams::take_measurement_failure(), Some(99));

    test_seams::reset_operation_counters();
    test_seams::arm_measurement_failure(99);
    let dispatch = fresh_dispatch();
    let mut spec = marker_spec(dispatch, &dir, &marker, &pid, &ready);
    spec.command_line.clear();
    test_seams::reset_close_attempts();
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
    assert_eq!(test_seams::measurement_calls(), 0);
    assert_eq!(test_seams::global_close_attempts(), 2);
    assert_eq!(test_seams::take_measurement_failure(), Some(99));

    // A valid admitted dispatch measures exactly once and releases its
    // ownership charge after completion.
    test_seams::reset_operation_counters();
    let dispatch = fresh_dispatch();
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
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(test_seams::measurement_calls(), 1);
    let report = registry
        .status_for_dispatch(dispatch)
        .expect("completed dispatch report");
    assert_eq!(report.phase, CustodyPhase::Reclaimed);
    assert!(registry.resources().iter().all(|row| !row.charged));
    registry.acknowledge(report.custody_id);
    assert_eq!(test_seams::measurement_calls(), 1);
}

#[test]
fn concurrent_executions_and_outstanding_custody_are_independent_admissions() {
    let _fixture = fixture_guard();
    let _ = helper_exe();
    let registry = WindowsOwnershipRegistry::fixture();
    let dir = temp_dir("resources-concurrent");
    let held_dispatch = fresh_dispatch();
    let held = registry
        .reserve_pre_creation(held_dispatch, ExecutionId(held_dispatch.0), ExecControl::new())
        .expect("held outstanding reservation");
    assert!(registry
        .resources()
        .iter()
        .any(|row| row.charged && row.report.dispatch_id == held_dispatch));

    let first = fresh_dispatch();
    let second = fresh_dispatch();
    let exe = helper_exe();
    let (first_run, second_run) = std::thread::scope(|scope| {
        let one = scope.spawn(|| {
            let mut spec = make_spec(
                ExecutionId(first.0),
                &exe,
                &["exit".to_string(), "0".to_string()],
                &dir,
                &simple_env(),
                Duration::from_secs(5),
                test_child_stdio(),
            );
            execute_process(&registry, first, &mut spec, ExecControl::new())
        });
        let two = scope.spawn(|| {
            let mut spec = make_spec(
                ExecutionId(second.0),
                &exe,
                &["exit".to_string(), "0".to_string()],
                &dir,
                &simple_env(),
                Duration::from_secs(5),
                test_child_stdio(),
            );
            execute_process(&registry, second, &mut spec, ExecControl::new())
        });
        (one.join().unwrap(), two.join().unwrap())
    });
    for run in [&first_run, &second_run] {
        assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert!(run.result.custody_id.is_none());
    }
    assert_eq!(test_seams::measurement_calls(), 2);
    assert!(registry
        .resources()
        .iter()
        .any(|row| row.charged && row.report.dispatch_id == held_dispatch));
    assert!(registry.resources().iter().filter(|row| row.charged).count() == 1);
    held.cancel_no_spawn();
    assert!(registry
        .resources()
        .iter()
        .all(|row| !row.charged));
    assert!(registry.status_for_dispatch(held_dispatch).is_none());
}

#[test]
fn cancellation_and_spawn_failure_release_after_admission_without_remeasurement() {
    let _fixture = fixture_guard();
    test_seams::arm_capture_spawn();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("resources-cancel");
    let marker = dir.join("ran");
    let pid = dir.join("pid");
    let ready = dir.join("ready");
    let control = ExecControl::new();
    let spec = marker_spec(dispatch, &dir, &marker, &pid, &ready);
    let (rx, thread) =
        spawn_supervisor(registry.clone(), dispatch, spec, control.clone());
    wait_for_file(&ready, Duration::from_secs(4));
    assert!(marker.exists());
    control.cancel();
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert_eq!(test_seams::measurement_calls(), 1);
    assert!(registry.resources().iter().all(|row| !row.charged));

    test_seams::reset_operation_counters();
    let dispatch = fresh_dispatch();
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &helper_exe(),
        &["exit".to_string(), "0".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        test_child_stdio(),
    );
    spec.application = dir.join("absent.exe");
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    assert!(matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert!(run.result.custody_id.is_none());
    assert_eq!(test_seams::measurement_calls(), 1);
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.resources().iter().all(|row| !row.charged));
}

#[test]
fn unresolved_cleanup_retains_custody_and_reclaims_without_remeasurement() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("resources-unresolved");
    test_seams::arm_job_query_failure(5, usize::MAX);
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &helper_exe(),
        &["exit".to_string(), "0".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        test_child_stdio(),
    );
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
    assert!(run.result.custody_id.is_some());
    assert_eq!(test_seams::measurement_calls(), 1);
    assert!(registry
        .resources()
        .iter()
        .any(|row| row.charged && row.report.dispatch_id == dispatch));
    test_seams::clear_job_query_failure();
    let report = wait_for_phase(&registry, dispatch, CustodyPhase::Reclaimed);
    registry.acknowledge(report.custody_id);
    let deadline = Instant::now() + Duration::from_secs(3);
    while registry.resources().iter().any(|row| row.charged) {
        assert!(Instant::now() < deadline, "reclaimed custody remained charged");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(test_seams::measurement_calls(), 1);
}

#[test]
fn candidate_default_policy_measurement_evidence_is_consistent_and_bounded() {
    let _fixture = fixture_guard();
    let snapshot = measure_system_commit().expect("exact system commit query");
    assert!(snapshot.page_size > 0);
    assert!(snapshot.commit_limit_bytes >= snapshot.commit_total_bytes);
    assert_eq!(
        snapshot.available_commit_bytes,
        snapshot.commit_limit_bytes - snapshot.commit_total_bytes
    );
    assert_eq!(
        CANDIDATE_RESOURCE_POLICY.active_process_limit,
        ACTIVE_PROCESS_LIMIT_CANDIDATE
    );
    assert_eq!(
        CANDIDATE_RESOURCE_POLICY.commit_admission_floor,
        COMMIT_ADMISSION_FLOOR_BYTES_CANDIDATE
    );
    assert_eq!(
        CANDIDATE_RESOURCE_POLICY.job_commit_cap,
        Some(JOB_COMMIT_CAP_BYTES_CANDIDATE)
    );
    let sized = CANDIDATE_RESOURCE_POLICY.size(snapshot);
    match &sized {
        Ok(plan) => {
            assert_eq!(plan.limits.active_process_limit, 256);
            assert_eq!(plan.limits.job_commit_limit, (snapshot.available_commit_bytes / 2).min(16 * 1024 * MIB));
        }
        Err(reason) => {
            assert!(snapshot.available_commit_bytes < COMMIT_ADMISSION_FLOOR_BYTES_CANDIDATE);
            assert!(reason.contains("below the admission floor"), "{reason}");
        }
    }
    eprintln!(
        "SE2-H4a resource snapshot: page_size={} commit_total_bytes={} commit_limit_bytes={} available_commit_bytes={} candidate_floor={} candidate_cap={:?} sized={:?}",
        snapshot.page_size,
        snapshot.commit_total_bytes,
        snapshot.commit_limit_bytes,
        snapshot.available_commit_bytes,
        CANDIDATE_RESOURCE_POLICY.commit_admission_floor,
        CANDIDATE_RESOURCE_POLICY.job_commit_cap,
        sized.map(|plan| plan.limits)
    );
}

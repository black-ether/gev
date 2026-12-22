//! SE2-H4b native coverage for Job Object resource-limit installation.
//!
//! These focused tests verify exact installed flags/values, pre-execution
//! ordering, fail-closed installation cleanup, retained-custody limits and
//! hidden-console compatibility. Broader resource-exhaustion and workload
//! experiments remain H4c.

use super::super::native::SystemCommitCounters;
use super::super::resources::{SizedResourceLimits, WindowsResourcePolicy};
use super::*;
use windows_sys::Win32::System::JobObjects::{
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

const MIB: u64 = 1024 * 1024;

fn expected_limit_flags() -> u32 {
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_JOB_MEMORY
}

fn exact_snapshot(available: u64) -> SystemCommitCounters {
    let page_size = 4096u64;
    let total_pages = 1024u64;
    SystemCommitCounters {
        commit_total_pages: total_pages,
        commit_limit_pages: total_pages + available / page_size,
        page_size,
    }
}

fn small_admitted_policy(active_process_limit: u32) -> WindowsResourcePolicy {
    WindowsResourcePolicy {
        active_process_limit,
        commit_admission_floor: MIB,
        job_commit_cap: None,
    }
}

#[test]
fn configured_private_job_installs_exact_flags_and_admitted_values() {
    let _fixture = fixture_guard();
    // This submitted limit is whole pages, so effective readback equals it.
    let limits = SizedResourceLimits {
        active_process_limit: 7,
        job_commit_limit: 3 * MIB + 4096,
    };
    let job = create_private_job_with_limits(limits).expect("configured private job");
    let raw = job.raw().expect("job raw");
    let info = query_job_extended_limits(raw).expect("query configured job limits");
    assert_eq!(
        info.BasicLimitInformation.LimitFlags,
        expected_limit_flags(),
        "exact Job Object flags"
    );
    assert_eq!(
        info.BasicLimitInformation.ActiveProcessLimit,
        limits.active_process_limit
    );
    assert_eq!(
        info.JobMemoryLimit,
        usize::try_from(limits.job_commit_limit).expect("test limit fits usize")
    );
    job.close().expect("close job");
}

#[test]
fn admitted_limits_are_installed_before_assignment_and_execution_without_remeasurement() {
    let _fixture = fixture_guard();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("job-limits-order");
    let exe = helper_exe();
    let marker = dir.join("ran");
    let pid = dir.join("pid");
    let ready = dir.join("ready");
    test_seams::arm_resource_policy(small_admitted_policy(5));
    // 4 MiB available -> exact 2 MiB ceiling with no lower clamp or cap.
    test_seams::arm_measurement_snapshot(exact_snapshot(4 * MIB));
    test_seams::arm_capture_setup_job();
    test_seams::arm_pre_resume_barrier();
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &[
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "0".to_string(),
        ],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        test_child_stdio(),
    );
    let (rx, thread) = spawn_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
    wait_pre_resume_barrier_entered();
    assert_eq!(test_seams::measurement_calls(), 1);
    assert_eq!(test_seams::assign_calls(), 1);
    assert_eq!(test_seams::resume_calls(), 0);
    assert!(
        !marker.exists(),
        "command must not execute before the limits are installed and retained"
    );
    let job_raw = test_seams::setup_job_raw().expect("setup job recorded") as HANDLE;
    let info = query_job_extended_limits(job_raw).expect("query job limits before resume");
    assert_eq!(
        info.BasicLimitInformation.LimitFlags,
        expected_limit_flags(),
        "exact Job Object flags before execution"
    );
    assert_eq!(info.BasicLimitInformation.ActiveProcessLimit, 5);
    assert_eq!(
        info.JobMemoryLimit,
        usize::try_from(2 * MIB).expect("test ceiling fits usize")
    );
    test_seams::release_pre_resume_barrier();
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert!(run.result.custody_id.is_none());
    assert!(marker.exists(), "command executed after limits were installed");
    assert_eq!(test_seams::measurement_calls(), 1);
    let report = registry
        .status_for_dispatch(dispatch)
        .expect("completed dispatch report");
    assert_eq!(report.phase, CustodyPhase::Reclaimed);
    registry.acknowledge(report.custody_id);
    assert!(registry.resources().iter().all(|row| !row.charged));
}

#[test]
fn limit_installation_failure_fails_closed_and_leaves_no_charge_or_process() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("job-limits-install-failure");
    let exe = helper_exe();
    let marker = dir.join("ran");
    let pid = dir.join("pid");
    let ready = dir.join("ready");
    test_seams::arm_resource_policy(small_admitted_policy(5));
    test_seams::arm_measurement_snapshot(exact_snapshot(4 * MIB));
    test_seams::arm_capture_setup_job();
    test_seams::arm_job_configuration_failure(1234);
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &[
            "marker_run".to_string(),
            marker.to_string_lossy().into_owned(),
            pid.to_string_lossy().into_owned(),
            ready.to_string_lossy().into_owned(),
            "0".to_string(),
        ],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        test_child_stdio(),
    );
    test_seams::reset_close_attempts();
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    let reason = match &run.result.outcome {
        ExecOutcome::SpawnFailed(reason) => reason,
        other => panic!("expected limit-installation refusal, got {other:?}"),
    };
    assert!(reason.contains("configuration failed"), "{reason}");
    assert!(reason.contains("Win32 error 1234"), "{reason}");
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert!(run.result.custody_id.is_none());
    assert_eq!(test_seams::measurement_calls(), 1);
    assert_eq!(test_seams::assign_calls(), 0);
    assert_eq!(test_seams::resume_calls(), 0);
    assert_eq!(test_seams::global_close_attempts(), 3);
    let job_raw = test_seams::setup_job_raw().expect("job created before configuration") as HANDLE;
    assert!(test_seams::handle_was_closed(job_raw));
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.outstanding().is_empty());
    assert!(registry.resources().is_empty());
    assert!(!marker.exists(), "failed installation must not create a process");
}

#[test]
fn retained_custody_keeps_the_installed_limits_until_disposal() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let dir = temp_dir("job-limits-retained");
    let exe = helper_exe();
    test_seams::arm_resource_policy(small_admitted_policy(9));
    test_seams::arm_measurement_snapshot(exact_snapshot(4 * MIB));
    test_seams::arm_capture_setup_job();
    test_seams::arm_job_query_failure(5, usize::MAX);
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
    assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
    let custody_id = run.result.custody_id.expect("residual custody id");
    let job_raw = test_seams::setup_job_raw().expect("setup job recorded") as HANDLE;
    assert!(handle_is_open(job_raw));
    let info = query_job_extended_limits(job_raw).expect("query retained job limits");
    assert_eq!(
        info.BasicLimitInformation.LimitFlags,
        expected_limit_flags(),
        "retained custody keeps kill-on-close and resource limits"
    );
    assert_eq!(info.BasicLimitInformation.ActiveProcessLimit, 9);
    assert_eq!(
        info.JobMemoryLimit,
        usize::try_from(2 * MIB).expect("test ceiling fits usize")
    );
    let report = registry.status(custody_id).expect("residual report");
    assert_ne!(report.phase, CustodyPhase::Reclaimed);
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
    assert!(test_seams::handle_was_closed(job_raw));
}

#[test]
fn hidden_console_process_completes_with_resource_limits_installed() {
    let _fixture = fixture_guard();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("job-limits-hidden-console");
    let exe = helper_exe();
    let (stdin_read, stdin_write) = create_pipe_pair();
    let _ = stdin_write.close();
    let (stdout_read, stdout_write) = create_pipe_pair();
    test_seams::arm_resource_policy(small_admitted_policy(16));
    // 64 MiB available -> exact 32 MiB ceiling, ample for the helper/conhost.
    test_seams::arm_measurement_snapshot(exact_snapshot(64 * MIB));
    test_seams::arm_capture_setup_job();
    test_seams::arm_pre_resume_barrier();
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &["console_probe".to_string()],
        &dir,
        &simple_env(),
        Duration::from_secs(5),
        WindowsChildStdio::new(stdin_read, stdout_write),
    );
    let (rx, thread) = spawn_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
    wait_pre_resume_barrier_entered();
    let job_raw = test_seams::setup_job_raw().expect("setup job recorded") as HANDLE;
    let info = query_job_extended_limits(job_raw).expect("query hidden-console job limits");
    assert_eq!(info.BasicLimitInformation.LimitFlags, expected_limit_flags());
    assert_eq!(info.BasicLimitInformation.ActiveProcessLimit, 16);
    assert_eq!(
        info.JobMemoryLimit,
        usize::try_from(32 * MIB).expect("test ceiling fits usize")
    );
    test_seams::release_pre_resume_barrier();
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert!(run.result.custody_id.is_none());
    let output = read_pipe_to_eof(stdout_read.raw().expect("stdout read raw"));
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("CONSOLE_BEGIN"), "{text}");
    assert!(text.contains("CONSOLE_END"), "{text}");
    assert!(
        text.lines().any(|line| line == "get_console_window=none"),
        "hidden console window absent: {text}"
    );
    assert!(
        text.lines()
            .find_map(|line| line.strip_prefix("console_process_count="))
            .and_then(|value| value.parse::<u32>().ok())
            .is_some_and(|count| count >= 1),
        "hidden console process count: {text}"
    );
    assert_eq!(test_seams::measurement_calls(), 1);
    assert!(registry.resources().iter().all(|row| !row.charged));
    let _ = stdout_read.close();
}

#[test]
fn odd_page_submitted_commit_reads_back_page_granular_effective_limit() {
    let _fixture = fixture_guard();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("job-limits-odd-page");
    let exe = helper_exe();
    let page_size = 4096u64;
    let available_pages = 262_145u64;
    let available = available_pages * page_size;
    let submitted = available / 2;
    assert_eq!(available, 1_073_745_920);
    assert_eq!(submitted, 536_872_960);
    assert_eq!(submitted % page_size, 2048);
    let effective = submitted - (submitted % page_size);
    assert_eq!(effective, 536_870_912);

    test_seams::arm_resource_policy(small_admitted_policy(256));
    test_seams::arm_measurement_snapshot(SystemCommitCounters {
        commit_total_pages: 1024,
        commit_limit_pages: 1024 + available_pages,
        page_size,
    });
    test_seams::arm_capture_setup_job();
    test_seams::arm_pre_resume_barrier();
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
    assert_eq!(test_seams::measurement_calls(), 1);
    let job_raw = test_seams::setup_job_raw().expect("setup job recorded") as HANDLE;
    let info = query_job_extended_limits(job_raw).expect("query odd-page job limits");
    assert_eq!(info.BasicLimitInformation.LimitFlags, expected_limit_flags());
    assert_eq!(info.BasicLimitInformation.ActiveProcessLimit, 256);
    assert_eq!(info.JobMemoryLimit, effective as usize);
    assert!(info.JobMemoryLimit < submitted as usize);
    test_seams::release_pre_resume_barrier();
    let run = await_supervisor(rx, thread, Duration::from_secs(5));
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert!(run.result.custody_id.is_none());
    assert_eq!(test_seams::measurement_calls(), 1);
    let report = registry
        .status_for_dispatch(dispatch)
        .expect("completed dispatch report");
    assert_eq!(report.phase, CustodyPhase::Reclaimed);
    registry.acknowledge(report.custody_id);
    assert!(registry.resources().iter().all(|row| !row.charged));
}

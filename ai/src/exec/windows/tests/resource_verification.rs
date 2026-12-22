//! SE2-H4c native resource-protection verification fixtures.
//!
//! Controlled experiments use deliberately small limits through the existing
//! internal test seams; representative workloads use the unmodified candidate
//! policy. Every fixture is bounded, serialized by `fixture_guard`, and relies
//! on the accepted executor cleanup/settlement paths.

use super::super::native::{
    query_job_active_processes, query_job_extended_limits, SystemCommitCounters,
};
use super::super::resources::{
    measure_system_commit, WindowsResourcePolicy, CANDIDATE_RESOURCE_POLICY,
};
use super::*;
use crate::exec::windows::transport::{
    execute_prepared, prepare_shell_and_env, PreparedShellEnv, ShellSelection,
};
use crate::exec::{
    CleanupStatus, CustodyPhase, DispatchId, ExecControl, ExecDialect, ExecOutcome, ExecResult,
    ExecutionId, PreparedExecRequest, ResolvedShell,
};
use std::ffi::OsString;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::OpenProcess;

const MIB: u64 = 1024 * 1024;

struct CleanupDir(PathBuf);

impl Drop for CleanupDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, Clone, Default)]
struct JobSamples {
    peak_active: u32,
    peak_pids: Vec<String>,
    peak_job_commit: u64,
    peak_process_commit: u64,
    samples: usize,
}

fn job_member_names(job: HANDLE) -> Vec<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        JobObjectBasicProcessIdList, QueryInformationJobObject,
        JOBOBJECT_BASIC_PROCESS_ID_LIST,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let mut storage = vec![0usize; 2 + 128];
    let mut returned = 0u32;
    let ok = unsafe {
        QueryInformationJobObject(
            job,
            JobObjectBasicProcessIdList,
            storage.as_mut_ptr().cast(),
            (storage.len() * std::mem::size_of::<usize>()) as u32,
            &mut returned,
        )
    };
    if ok == 0 {
        return Vec::new();
    }
    let header = storage.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST;
    let count = unsafe { (*header).NumberOfProcessIdsInList as usize };
    let mut names = Vec::new();
    for index in 0..count.min(128) {
        let pid = storage[1 + index] as u32;
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            names.push(format!("{pid}:open_failed"));
            continue;
        }
        let mut buffer = [0u16; 260];
        let mut len = buffer.len() as u32;
        let named = unsafe {
            QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut len)
        };
        let image = if named != 0 {
            String::from_utf16_lossy(&buffer[..len as usize])
        } else {
            "query_failed".to_string()
        };
        unsafe { CloseHandle(process) };
        names.push(format!("{pid}:{image}"));
    }
    names
}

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

fn small_policy(
    active_process_limit: u32,
    commit_admission_floor: u64,
    job_commit_cap: Option<u64>,
) -> WindowsResourcePolicy {
    WindowsResourcePolicy {
        active_process_limit,
        commit_admission_floor,
        job_commit_cap,
    }
}

fn piped_stdio() -> (WindowsChildStdio, OwnedHandle) {
    let (stdin_read, stdin_write) = create_pipe_pair();
    stdin_write.close().expect("close stdin writer");
    let (stdout_read, stdout_write) = create_pipe_pair();
    (
        WindowsChildStdio::new(stdin_read, stdout_write),
        stdout_read,
    )
}

fn sample_job(samples: &mut JobSamples) {
    let Some(raw) = test_seams::setup_job_raw() else {
        return;
    };
    let raw = raw as HANDLE;
    if let Ok(active) = query_job_active_processes(raw) {
        if active > samples.peak_active {
            samples.peak_active = active;
            samples.peak_pids = job_member_names(raw);
        }
        samples.samples += 1;
    }
    if let Ok(info) = query_job_extended_limits(raw) {
        samples.peak_job_commit = samples
            .peak_job_commit
            .max(info.PeakJobMemoryUsed as u64);
        samples.peak_process_commit = samples
            .peak_process_commit
            .max(info.PeakProcessMemoryUsed as u64);
        samples.samples += 1;
    }
}

fn await_sampled(
    rx: mpsc::Receiver<WindowsProcessRun>,
    handle: std::thread::JoinHandle<()>,
    bound: Duration,
) -> (WindowsProcessRun, JobSamples) {
    let deadline = Instant::now() + bound;
    let mut samples = JobSamples::default();
    loop {
        sample_job(&mut samples);
        match rx.try_recv() {
            Ok(run) => {
                handle.join().expect("supervisor thread panicked");
                return (run, samples);
            }
            Err(mpsc::TryRecvError::Empty) => {
                assert!(Instant::now() < deadline, "supervisor did not return");
                thread::sleep(Duration::from_millis(2));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                handle.join().expect("supervisor thread panicked");
                panic!("supervisor result channel disconnected");
            }
        }
    }
}

/// Run one direct helper spec through the accepted supervisor while sampling
/// job accounting, returning the run, captured stdout, and observed peaks.
fn run_direct(
    registry: Arc<WindowsOwnershipRegistry>,
    dispatch: DispatchId,
    args: &[String],
    dir: &Path,
    timeout: Duration,
) -> (WindowsProcessRun, String, JobSamples) {
    test_seams::arm_capture_setup_job();
    let (stdio, stdout_read) = piped_stdio();
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &helper_exe(),
        args,
        dir,
        &simple_env(),
        timeout,
        stdio,
    );
    let (rx, handle) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
    let (run, samples) = await_sampled(rx, handle, timeout + Duration::from_secs(6));
    let output = String::from_utf8_lossy(&read_pipe_to_eof(
        stdout_read.raw().expect("stdout read raw"),
    ))
    .into_owned();
    stdout_read.close().expect("close stdout read");
    (run, output, samples)
}

fn output_line<'a>(output: &'a str, prefix: &str) -> &'a str {
    output
        .lines()
        .find(|line| line.starts_with(prefix))
        .unwrap_or_else(|| panic!("missing {prefix:?} line in output:\n{output}"))
}

fn token_u32(line: &str, key: &str) -> u32 {
    let prefix = format!("{key}=");
    line.split_whitespace()
        .find_map(|part| part.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("missing token {key}= in {line:?}"))
        .parse()
        .unwrap_or_else(|_| panic!("invalid token {key}= in {line:?}"))
}

fn assert_reclaimed(
    registry: &WindowsOwnershipRegistry,
    dispatch: DispatchId,
    result: &ExecResult,
    context: &str,
) {
    assert_eq!(result.cleanup, CleanupStatus::Complete, "{context}");
    assert!(result.custody_id.is_none(), "{context}: retained custody");
    let report = registry
        .status_for_dispatch(dispatch)
        .unwrap_or_else(|| panic!("{context}: missing custody report"));
    assert_eq!(report.phase, CustodyPhase::Reclaimed, "{context}");
    let deadline = Instant::now() + Duration::from_secs(3);
    while registry.resources().iter().any(|row| row.charged) {
        assert!(Instant::now() < deadline, "{context}: charge not released");
        thread::sleep(Duration::from_millis(2));
    }
    registry.acknowledge(report.custody_id);
}

static NEXT_EXECUTION: AtomicU64 = AtomicU64::new(1);

fn prepared_shell(dialect: ExecDialect) -> PreparedShellEnv {
    let name = match dialect {
        ExecDialect::Bash => "bash",
        ExecDialect::PowerShell7 => "pwsh",
        ExecDialect::Sh => unreachable!(),
    };
    let host_env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    prepare_shell_and_env(ShellSelection::Explicit(name), &host_env, &[], &[])
        .unwrap_or_else(|reason| panic!("resolve {name} failed: {reason}"))
}

fn shell_request(
    prepared: &PreparedShellEnv,
    command: &str,
    cwd: PathBuf,
    timeout: Duration,
) -> PreparedExecRequest {
    PreparedExecRequest {
        execution_id: ExecutionId(NEXT_EXECUTION.fetch_add(1, Ordering::SeqCst)),
        dispatch_id: DispatchId::mint(),
        command: command.to_string(),
        shell: ResolvedShell {
            dialect: prepared.shell.dialect,
            executable: prepared.shell.executable.clone(),
        },
        cwd,
        env: prepared.env.clone(),
        timeout,
        timeout_clamped: false,
        output_limits: Default::default(),
        redaction: Default::default(),
    }
}

fn shell_quote(dialect: ExecDialect, value: &str) -> String {
    match dialect {
        ExecDialect::Bash => format!("'{}'", value.replace('\'', "'\\''")),
        ExecDialect::PowerShell7 => format!("'{}'", value.replace('\'', "''")),
        ExecDialect::Sh => unreachable!(),
    }
}

fn helper_invocation(dialect: ExecDialect, helper: &Path, args: &[&str]) -> String {
    let mut command = match dialect {
        ExecDialect::Bash => shell_quote(dialect, &helper.to_string_lossy()),
        ExecDialect::PowerShell7 => {
            format!("& {}", shell_quote(dialect, &helper.to_string_lossy()))
        }
        ExecDialect::Sh => unreachable!(),
    };
    for arg in args {
        command.push(' ');
        command.push_str(&shell_quote(dialect, arg));
    }
    command
}

fn shell_exit_command(dialect: ExecDialect, helper_command: &str) -> String {
    match dialect {
        ExecDialect::Bash => format!("{helper_command}; exit $?"),
        ExecDialect::PowerShell7 => format!("{helper_command}; exit $LASTEXITCODE"),
        ExecDialect::Sh => unreachable!(),
    }
}

/// Run a prepared request through the production executor while sampling the
/// setup Job Object's native accounting.
fn run_shell_sampled(
    registry: &WindowsOwnershipRegistry,
    req: &PreparedExecRequest,
    control: ExecControl,
) -> (ExecResult, JobSamples) {
    test_seams::arm_capture_setup_job();
    let dispatch = req.dispatch_id;
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    let mut samples = JobSamples::default();
    let result = thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let result = execute_prepared(registry, dispatch, req, control);
            let _ = tx.send(result);
        });
        let result = loop {
            sample_job(&mut samples);
            match rx.try_recv() {
                Ok(result) => break result,
                Err(mpsc::TryRecvError::Empty) => {
                    assert!(
                        started.elapsed() < Duration::from_secs(30),
                        "shell workload did not return within bound"
                    );
                    thread::sleep(Duration::from_millis(2));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    panic!("shell worker disconnected without result")
                }
            }
        };
        worker.join().expect("shell worker panicked");
        result
    });
    (result, samples)
}

fn assert_captured_complete(result: &ExecResult, context: &str) {
    assert_eq!(result.cleanup, CleanupStatus::Complete, "{context}");
    assert!(
        result
            .stream
            .as_ref()
            .is_some_and(|stream| stream.complete && stream.eof_reached),
        "{context}: stream incomplete: {:?}",
        result.stream
    );
}

#[test]
fn active_process_limit_enforced_with_control_and_nested_job_containment() {
    let _fixture = fixture_guard();
    let dir = temp_dir("h4c-process-limit");
    let _cleanup = CleanupDir(dir.clone());
    let args = vec![
        "process_spawn".to_string(),
        "3".to_string(),
        "500".to_string(),
    ];

    // Limit 3: excess creation fails inside the tree.
    test_seams::arm_resource_policy(small_policy(3, MIB, None));
    test_seams::arm_measurement_snapshot(exact_snapshot(64 * MIB));
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let (run, output, samples) = run_direct(
        registry.clone(),
        dispatch,
        &args,
        &dir,
        Duration::from_secs(10),
    );
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0), "{output}");
    assert_reclaimed(&registry, dispatch, &run.result, "active limit");
    let total = output_line(&output, "SPAWN_TOTAL ");
    let ok = token_u32(total, "ok");
    let fail = token_u32(total, "fail");
    println!(
        "H4C active-limit: limit=3 ok={ok} fail={fail} peak_active={} samples={} peak_members={:?} observed={}",
        samples.peak_active,
        samples.samples,
        samples.peak_pids,
        output
            .lines()
            .filter(|line| line.starts_with("SPAWN_FAIL") || line.starts_with("SPAWN_TOTAL"))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    assert_eq!(ok + fail, 3, "unexpected spawn total:\n{output}");
    assert!(fail >= 1, "limit 3 did not refuse excess creation:\n{output}");
    assert!(ok <= 2, "too many processes admitted under limit 3:\n{output}");
    // ActiveProcessLimit counts the leader and created children; the
    // system-created hidden console host is an ordinary member in job
    // accounting, so observed ActiveProcesses can be limit + 1 while excess
    // child creation still fails.
    assert!(samples.peak_active <= 4, "{samples:?}");
    assert!(
        samples.peak_pids.iter().any(|p| p.contains("conhost.exe")),
        "hidden console host not observed at peak: {samples:?}"
    );

    // No-limit control: same helper tree completes all three children.
    test_seams::reset_operation_counters();
    test_seams::arm_resource_policy(small_policy(64, MIB, None));
    test_seams::arm_measurement_snapshot(exact_snapshot(64 * MIB));
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let (run, output, samples) = run_direct(
        registry.clone(),
        dispatch,
        &args,
        &dir,
        Duration::from_secs(10),
    );
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0), "{output}");
    assert_reclaimed(&registry, dispatch, &run.result, "active-limit control");
    let total = output_line(&output, "SPAWN_TOTAL ");
    assert_eq!(token_u32(total, "ok"), 3, "{output}");
    assert_eq!(token_u32(total, "fail"), 0, "{output}");
    assert!(samples.peak_active >= 4, "control peak {samples:?}");
    println!(
        "H4C active-limit-control: limit=64 ok=3 fail=0 peak_active={} peak_members={:?}",
        samples.peak_active, samples.peak_pids
    );

    // Nested job: the inner job does not escape the ancestor's active limit.
    test_seams::reset_operation_counters();
    test_seams::arm_resource_policy(small_policy(4, MIB, None));
    test_seams::arm_measurement_snapshot(exact_snapshot(64 * MIB));
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let nested_args = vec![
        "nested_limit".to_string(),
        "4".to_string(),
        "500".to_string(),
    ];
    let (run, output, samples) = run_direct(
        registry.clone(),
        dispatch,
        &nested_args,
        &dir,
        Duration::from_secs(10),
    );
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0), "{output}");
    assert_reclaimed(&registry, dispatch, &run.result, "nested active limit");
    let total = output_line(&output, "NESTED_TOTAL ");
    let spawned = token_u32(total, "spawned");
    let spawn_fail = token_u32(total, "spawn_fail");
    let assigned = token_u32(total, "assigned");
    assert_eq!(spawned + spawn_fail, 4, "{output}");
    assert!(
        spawn_fail >= 1,
        "nested excess was not refused:\n{output}"
    );
    assert!(
        assigned >= 1,
        "nested child never joined inner job:\n{output}"
    );
    println!(
        "H4C nested-limit: limit=4 {total} peak_active={} peak_members={:?}",
        samples.peak_active, samples.peak_pids
    );
    assert!(spawned + 1 <= 4, "nested active cap: {total}");
    assert!(samples.peak_active <= 5, "{samples:?}");
    assert!(samples.peak_pids.iter().any(|p| p.contains("conhost.exe")));
}

#[test]
fn genuine_nested_job_grandchildren_and_flag_off_controls() {
    let _fixture = fixture_guard();
    let dir = temp_dir("h4c-genuine-controls");
    let _cleanup = CleanupDir(dir.clone());

    // Genuine nested job: the outer leader spawns a child that joins an inner
    // job before creating grandchildren. The inner-job member's children
    // remain bounded by the ancestor job's active-process limit.
    test_seams::reset_operation_counters();
    test_seams::arm_resource_policy(small_policy(4, MIB, None));
    test_seams::arm_measurement_snapshot(exact_snapshot(64 * MIB));
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let args = vec![
        "nested_grandchildren".to_string(),
        "3".to_string(),
        "700".to_string(),
    ];
    let (run, output, samples) = run_direct(
        registry.clone(),
        dispatch,
        &args,
        &dir,
        Duration::from_secs(10),
    );
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0), "{output}");
    assert_reclaimed(&registry, dispatch, &run.result, "genuine nested control");
    assert!(
        output_line(&output, "GRAND_JOIN ").contains("ok"),
        "inner job join failed:\n{output}"
    );
    let total = output_line(&output, "GRAND_TOTAL ");
    let spawned = token_u32(total, "spawned");
    let fail = token_u32(total, "fail");
    assert_eq!(spawned, 2, "nested grandchildren:\n{output}");
    assert_eq!(fail, 1, "nested grandchildren:\n{output}");
    assert_eq!(spawned + fail, 3, "{output}");
    assert!(samples.peak_active <= 5, "{samples:?}");
    println!(
        "H4C genuine-nested-limit: limit=4 {total} peak_active={} peak_members={:?}",
        samples.peak_active, samples.peak_pids
    );

    // Flag-off control: the same leader/children topology under a job with
    // KILL_ON_JOB_CLOSE and JOB_MEMORY set but ACTIVE_PROCESS unset. The
    // ActiveProcessLimit field is deliberately 3 yet ignored without its flag.
    let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    let job = OwnedHandle::from_null_on_failure(raw).expect("flag-off control job");
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_JOB_MEMORY;
    info.BasicLimitInformation.ActiveProcessLimit = 3;
    info.JobMemoryLimit = usize::try_from(256 * MIB).expect("control ceiling fits usize");
    let configured = unsafe {
        SetInformationJobObject(
            job.raw().expect("job raw"),
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    assert_ne!(
        configured, 0,
        "configure flag-off job failed: {}",
        unsafe { GetLastError() }
    );
    let ready = dir.join("flag-off.ready");
    let trigger = dir.join("flag-off.trigger");
    let helper = Command::new(helper_exe())
        .args([
            "process_spawn_wait",
            "3",
            "300",
            ready.to_string_lossy().as_ref(),
            trigger.to_string_lossy().as_ref(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flag-off helper");
    let pid: u32 = wait_for_file(&ready, Duration::from_secs(3))
        .trim()
        .parse()
        .expect("helper pid");
    let process = unsafe { OpenProcess(0x0001 | 0x0100 | 0x1000, 0, pid) };
    assert!(
        !process.is_null(),
        "open flag-off helper failed: {}",
        unsafe { GetLastError() }
    );
    let assigned = unsafe {
        windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(
            job.raw().expect("job raw"),
            process,
        )
    };
    let assign_error = unsafe { GetLastError() };
    unsafe { CloseHandle(process) };
    assert_ne!(
        assigned, 0,
        "assign flag-off helper to job failed: {assign_error}"
    );
    std::fs::write(&trigger, "go").expect("release flag-off helper");
    let result = helper.wait_with_output().expect("flag-off helper completes");
    let output = String::from_utf8_lossy(&result.stdout);
    assert!(result.status.success(), "{output}");
    let total = output_line(&output, "SPAWN_TOTAL ");
    assert_eq!(token_u32(total, "ok"), 3, "{output}");
    assert_eq!(token_u32(total, "fail"), 0, "{output}");
    let readback = query_job_extended_limits(job.raw().expect("job raw"))
        .expect("query flag-off job limits");
    assert_eq!(
        readback.BasicLimitInformation.LimitFlags,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_JOB_MEMORY
    );
    // Without ACTIVE_PROCESS, Windows ignores the submitted field and
    // reports zero on readback; all three children still spawned.
    assert_eq!(readback.BasicLimitInformation.ActiveProcessLimit, 0);
    job.close().expect("close flag-off job");
    println!(
        "H4C flag-off-control: flags=0x2200 active_field=3 {total} assigned=true"
    );
}

#[test]
fn aggregate_job_commit_enforced_across_multiple_children_and_controls() {
    let _fixture = fixture_guard();
    let dir = temp_dir("h4c-commit-limit");
    let _cleanup = CleanupDir(dir.clone());

    // Aggregate: 192 MiB available -> 96 MiB job ceiling. Each 72 MiB child
    // is below the ceiling, but two together exceed the job's aggregate.
    test_seams::arm_resource_policy(small_policy(32, MIB, None));
    test_seams::arm_measurement_snapshot(exact_snapshot(192 * MIB));
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let args = vec![
        "memory_parent".to_string(),
        "2".to_string(),
        (72 * MIB).to_string(),
        "700".to_string(),
    ];
    let (run, output, samples) = run_direct(
        registry.clone(),
        dispatch,
        &args,
        &dir,
        Duration::from_secs(12),
    );
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0), "{output}");
    assert_reclaimed(&registry, dispatch, &run.result, "aggregate commit");
    let waits: Vec<&str> = output
        .lines()
        .filter(|line| line.starts_with("TREE_WAIT "))
        .collect();
    assert_eq!(waits.len(), 2, "{output}");
    assert!(
        waits.iter().any(|line| line.contains("code=Some(0)")),
        "no below-ceiling child succeeded:\n{output}"
    );
    assert!(
        waits.iter().any(|line| line.contains("code=Some(17)")),
        "no child observed allocation failure:\n{output}"
    );
    println!(
        "H4C aggregate-commit: ceiling_bytes={} child_bytes={} peak_job_commit={} peak_active={} waits={} failures={} output={}",
        96 * MIB,
        72 * MIB,
        samples.peak_job_commit,
        samples.peak_active,
        waits.join(" | "),
        output
            .lines()
            .filter(|line| line.starts_with("ALLOC_FAIL"))
            .collect::<Vec<_>>()
            .join(" | "),
        output.lines().collect::<Vec<_>>().join(" // ")
    );
    assert!(output.contains("ALLOC_FAIL"), "{output}");
    // Native PeakJobMemoryUsed is not bounded by the configured ceiling on a
    // denied allocation: it includes the attempted peak (see aggregate/single
    // over-limit runs). Enforcement evidence is the child-side error 1455 and
    // truthful exit status, not the peak field alone.
    println!(
        "H4C aggregate-commit-summary: ceiling_bytes={} child_bytes={} peak_job_commit={} peak_process_commit={} peak_active={} waits={} failures={}",
        96 * MIB,
        72 * MIB,
        samples.peak_job_commit,
        samples.peak_process_commit,
        samples.peak_active,
        waits.join(" | "),
        output
            .lines()
            .filter(|line| line.starts_with("ALLOC_FAIL"))
            .collect::<Vec<_>>()
            .join(" | ")
    );

    // Aggregate control: two 32 MiB children complete under the same ceiling.
    test_seams::reset_operation_counters();
    test_seams::arm_resource_policy(small_policy(32, MIB, None));
    test_seams::arm_measurement_snapshot(exact_snapshot(192 * MIB));
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let control_args = vec![
        "memory_parent".to_string(),
        "2".to_string(),
        (32 * MIB).to_string(),
        "300".to_string(),
    ];
    let (run, output, samples) = run_direct(
        registry.clone(),
        dispatch,
        &control_args,
        &dir,
        Duration::from_secs(10),
    );
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0), "{output}");
    assert_reclaimed(&registry, dispatch, &run.result, "aggregate control");
    let waits: Vec<&str> = output
        .lines()
        .filter(|line| line.starts_with("TREE_WAIT "))
        .collect();
    assert_eq!(waits.len(), 2, "{output}");
    assert!(
        waits.iter().all(|line| line.contains("code=Some(0)")),
        "aggregate control failed:\n{output}"
    );
    println!(
        "H4C aggregate-commit-control: ceiling_bytes={} child_bytes={} peak_job_commit={}",
        96 * MIB,
        32 * MIB,
        samples.peak_job_commit
    );

    // Single-process enforcement and below-ceiling control.
    for (chunk_mib, expected_ok, expected_code, label) in [
        (64u64, 0u32, 17i32, "over"),
        (8u64, 2u32, 0i32, "under"),
    ] {
        test_seams::reset_operation_counters();
        test_seams::arm_resource_policy(small_policy(32, MIB, None));
        // 96 MiB available -> 48 MiB ceiling.
        test_seams::arm_measurement_snapshot(exact_snapshot(96 * MIB));
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let single_args = vec![
            "memory_alloc".to_string(),
            (chunk_mib * MIB).to_string(),
            "2".to_string(),
            "300".to_string(),
        ];
        let (run, output, samples) = run_direct(
            registry.clone(),
            dispatch,
            &single_args,
            &dir,
            Duration::from_secs(10),
        );
        assert_eq!(
            run.result.outcome,
            ExecOutcome::Exited(expected_code),
            "{label}: {output}"
        );
        assert_reclaimed(&registry, dispatch, &run.result, label);
        let total = output_line(&output, "ALLOC_TOTAL");
        assert_eq!(token_u32(total, "ok"), expected_ok, "{label}: {output}");
        println!(
            "H4C single-commit-{label}: ceiling_bytes={} chunk_bytes={} outcome={:?} peak_job_commit={} peak_process_commit={} line={}",
            48 * MIB,
            chunk_mib * MIB,
            run.result.outcome,
            samples.peak_job_commit,
            samples.peak_process_commit,
            total
        );
    }
}

#[test]
fn hidden_console_infrastructure_is_accounted_in_job_resources() {
    let _fixture = fixture_guard();
    let dir = temp_dir("h4c-hidden-console");
    let _cleanup = CleanupDir(dir.clone());
    let ready = dir.join("ready");
    test_seams::arm_resource_policy(small_policy(16, MIB, None));
    test_seams::arm_measurement_snapshot(exact_snapshot(128 * MIB));
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let args = vec![
        "console_hold".to_string(),
        ready.to_string_lossy().into_owned(),
        "900".to_string(),
    ];
    let (run, output, samples) = run_direct(
        registry.clone(),
        dispatch,
        &args,
        &dir,
        Duration::from_secs(10),
    );
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0), "{output}");
    assert_reclaimed(&registry, dispatch, &run.result, "hidden console");
    let begin = output_line(&output, "CONSOLE_HOLD_BEGIN ");
    assert!(begin.contains("window=none"), "{output}");
    assert!(
        samples.peak_active >= 2,
        "hidden console host not observed as an ordinary job member: {samples:?} {output}"
    );
    assert!(ready.exists());
    println!(
        "H4C hidden-console-accounting: limit=16 ceiling_bytes={} peak_active={} peak_job_commit={} samples={} helper={}",
        64 * MIB,
        samples.peak_active,
        samples.peak_job_commit,
        samples.samples,
        begin
    );
}

#[test]
fn shell_paths_enforce_active_process_and_job_commit_limits() {
    let _fixture = fixture_guard();
    let helper = helper_exe();
    let root = temp_dir("h4c-shell-limits");
    let _cleanup = CleanupDir(root.clone());
    for (dialect, name) in [
        (ExecDialect::Bash, "git-bash"),
        (ExecDialect::PowerShell7, "powershell7"),
    ] {
        let prepared = prepared_shell(dialect);
        let cwd = root.join(name);
        std::fs::create_dir_all(&cwd).expect("create shell workload cwd");

        // Active-process enforcement through the production shell path.
        test_seams::reset_operation_counters();
        test_seams::arm_resource_policy(small_policy(5, MIB, None));
        test_seams::arm_measurement_snapshot(exact_snapshot(1024 * MIB));
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let helper_cmd = helper_invocation(
            dialect,
            &helper,
            &["process_spawn", "4", "600"],
        );
        let req = shell_request(
            &prepared,
            &shell_exit_command(dialect, &helper_cmd),
            cwd.clone(),
            Duration::from_secs(20),
        );
        let dispatch = req.dispatch_id;
        let (result, samples) = run_shell_sampled(&registry, &req, ExecControl::new());
        println!(
            "H4C shell-active-raw: dialect={name} outcome={:?} cleanup={:?} peak_active={} peak_members={:?} output={}",
            result.outcome,
            result.cleanup,
            samples.peak_active,
            samples.peak_pids,
            result.output.text.lines().collect::<Vec<_>>().join(" // ")
        );
        assert_eq!(result.outcome, ExecOutcome::Exited(0), "{name}: {:?}", result.output.text);
        assert_captured_complete(&result, &format!("{name}: active limit"));
        assert_reclaimed(&registry, dispatch, &result, &format!("{name}: active limit"));
        let total = output_line(&result.output.text, "SPAWN_TOTAL ");
        let ok = token_u32(total, "ok");
        let fail = token_u32(total, "fail");
        assert!(fail >= 1, "{name}: active limit not enforced:\n{}", result.output.text);
        assert_eq!(ok + fail, 4, "{name}: {}", result.output.text);
        assert!(samples.peak_active <= 6, "{name}: {samples:?}");
        assert!(samples.peak_pids.iter().any(|p| p.contains("conhost.exe")));
        println!(
            "H4C shell-active: dialect={name} limit=5 ok={ok} fail={fail} peak_active={} failure={}",
            samples.peak_active,
            result
                .output
                .text
                .lines()
                .filter(|line| line.starts_with("SPAWN_FAIL"))
                .collect::<Vec<_>>()
                .join(" | ")
        );

        // Job-commit enforcement: 1024 MiB available -> 512 MiB ceiling.
        // A 640 MiB allocation must fail; a 16 MiB control completes.
        for (chunk_mib, expected_code, expected_ok, label) in [
            (640u64, 17i32, 0u32, "over"),
            (16u64, 0i32, 1u32, "under"),
        ] {
            test_seams::reset_operation_counters();
            test_seams::arm_resource_policy(small_policy(32, MIB, None));
            test_seams::arm_measurement_snapshot(exact_snapshot(1024 * MIB));
            let registry = Arc::new(WindowsOwnershipRegistry::fixture());
            let helper_cmd = helper_invocation(
                dialect,
                &helper,
                &[
                    "memory_alloc",
                    &(chunk_mib * MIB).to_string(),
                    "1",
                    "300",
                ],
            );
            let req = shell_request(
                &prepared,
                &shell_exit_command(dialect, &helper_cmd),
                cwd.clone(),
                Duration::from_secs(20),
            );
            let dispatch = req.dispatch_id;
            let (result, samples) = run_shell_sampled(&registry, &req, ExecControl::new());
            assert_eq!(
                result.outcome,
                ExecOutcome::Exited(expected_code),
                "{name} {label}: {:?}\n{}",
                result.outcome, result.output.text
            );
            assert_captured_complete(&result, &format!("{name}: commit {label}"));
            assert_reclaimed(
                &registry,
                dispatch,
                &result,
                &format!("{name}: commit {label}"),
            );
            let total = output_line(&result.output.text, "ALLOC_TOTAL");
            assert_eq!(
                token_u32(total, "ok"),
                expected_ok,
                "{name} {label}: {}",
                result.output.text
            );
            if label == "under" {
                assert!(
                    samples.peak_job_commit <= 512 * MIB,
                    "{name} {label}: {samples:?}"
                );
            }
            println!(
                "H4C shell-commit-{label}: dialect={name} ceiling_bytes={} chunk_bytes={} outcome={:?} peak_job_commit={} peak_process_commit={} line={}",
                512 * MIB,
                chunk_mib * MIB,
                result.outcome,
                samples.peak_job_commit,
                samples.peak_process_commit,
                total
            );
        }
    }
}

#[test]
fn limit_encounter_reports_truthful_output_and_subsequent_execution_works() {
    let _fixture = fixture_guard();
    let helper = helper_exe();
    let prepared = prepared_shell(ExecDialect::Bash);
    let cwd = temp_dir("h4c-lifecycle-output");
    let _cleanup = CleanupDir(cwd.clone());
    std::fs::create_dir_all(&cwd).expect("create cwd");
    test_seams::arm_resource_policy(small_policy(32, MIB, None));
    // 192 MiB available -> 96 MiB ceiling.
    test_seams::arm_measurement_snapshot(exact_snapshot(192 * MIB));
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());

    let over_cmd = helper_invocation(
        ExecDialect::Bash,
        &helper,
        &["memory_alloc", &(128 * MIB).to_string(), "1", "0"],
    );
    let req = shell_request(
        &prepared,
        &shell_exit_command(ExecDialect::Bash, &over_cmd),
        cwd.clone(),
        Duration::from_secs(20),
    );
    let dispatch = req.dispatch_id;
    let (result, samples) = run_shell_sampled(&registry, &req, ExecControl::new());
    assert_eq!(
        result.outcome,
        ExecOutcome::Exited(17),
        "leader outcome must stay truthful: {:?}",
        result.output.text
    );
    assert_captured_complete(&result, "limit encounter");
    assert_reclaimed(&registry, dispatch, &result, "limit encounter");
    assert!(result.output.text.contains("ALLOC_FAIL"), "{}", result.output.text);
    assert!(result.output.text.contains("ALLOC_TOTAL ok=0"), "{}", result.output.text);
    assert_eq!(test_seams::measurement_calls(), 1);
    println!(
        "H4C lifecycle-limit-encounter: outcome={:?} cleanup={:?} peak_job_commit={} peak_process_commit={} output={}",
        result.outcome,
        result.cleanup,
        samples.peak_job_commit,
        samples.peak_process_commit,
        result.output.text.lines().collect::<Vec<_>>().join(" | ")
    );

    // Successful settlement releases ownership; the next dispatch succeeds.
    let under_cmd = helper_invocation(
        ExecDialect::Bash,
        &helper,
        &["memory_alloc", &(8 * MIB).to_string(), "1", "0"],
    );
    let req = shell_request(
        &prepared,
        &shell_exit_command(ExecDialect::Bash, &under_cmd),
        cwd,
        Duration::from_secs(20),
    );
    let dispatch = req.dispatch_id;
    let (result, samples) = run_shell_sampled(&registry, &req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0), "{:?}", result.output.text);
    assert_captured_complete(&result, "subsequent execution");
    assert_reclaimed(&registry, dispatch, &result, "subsequent execution");
    assert!(result.output.text.contains("ALLOC_TOTAL ok=1"), "{}", result.output.text);
    assert_eq!(test_seams::measurement_calls(), 2);
    println!(
        "H4C lifecycle-subsequent: outcome={:?} cleanup={:?} peak_job_commit={} measurements={}",
        result.outcome,
        result.cleanup,
        samples.peak_job_commit,
        test_seams::measurement_calls()
    );
}

#[test]
fn cancellation_timeout_and_unresolved_cleanup_preserve_limits_and_release() {
    let _fixture = fixture_guard();
    let root = temp_dir("h4c-lifecycle");
    let _cleanup = CleanupDir(root.clone());
    let helper = helper_exe();

    // Timeout with a live contained process tree under small limits.
    test_seams::reset_operation_counters();
    test_seams::arm_resource_policy(small_policy(8, MIB, None));
    test_seams::arm_measurement_snapshot(exact_snapshot(128 * MIB));
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let timeout_dir = root.join("timeout");
    std::fs::create_dir_all(&timeout_dir).expect("timeout dir");
    let (ready, trigger, leader_pid, desc_pid, desc_ready) = (
        timeout_dir.join("leader.ready"),
        timeout_dir.join("trigger"),
        timeout_dir.join("leader.pid"),
        timeout_dir.join("desc.pid"),
        timeout_dir.join("desc.ready"),
    );
    let args = vec![
        "leader_descendant".to_string(),
        leader_pid.to_string_lossy().into_owned(),
        desc_pid.to_string_lossy().into_owned(),
        desc_ready.to_string_lossy().into_owned(),
        ready.to_string_lossy().into_owned(),
        trigger.to_string_lossy().into_owned(),
    ];
    let (stdio, stdout_read) = piped_stdio();
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &helper,
        &args,
        &timeout_dir,
        &simple_env(),
        Duration::from_millis(900),
        stdio,
    );
    let (rx, handle) =
        spawn_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
    wait_for_file(&ready, Duration::from_secs(5));
    let descendant = TestProcess::open(read_pid(&desc_pid));
    let leader = TestProcess::open(read_pid(&leader_pid));
    assert!(descendant.is_alive(), "descendant not alive before timeout");
    let run = await_supervisor(rx, handle, Duration::from_secs(6));
    assert_eq!(run.result.outcome, ExecOutcome::TimedOut);
    assert_reclaimed(&registry, dispatch, &run.result, "timeout");
    assert!(
        descendant.wait_signaled(Duration::from_secs(3)),
        "timeout left descendant alive"
    );
    assert!(
        leader.wait_signaled(Duration::from_secs(3)),
        "timeout left leader alive"
    );
    let _ = stdout_read.close();
    println!(
        "H4C lifecycle-timeout: outcome={:?} cleanup={:?} elapsed_ms={} descendant_signaled=true",
        run.result.outcome,
        run.result.cleanup,
        run.result.duration.as_millis()
    );

    // Cancellation with a live contained process tree under small limits.
    test_seams::reset_operation_counters();
    test_seams::arm_resource_policy(small_policy(8, MIB, None));
    test_seams::arm_measurement_snapshot(exact_snapshot(128 * MIB));
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let cancel_dir = root.join("cancel");
    std::fs::create_dir_all(&cancel_dir).expect("cancel dir");
    let (ready, trigger, leader_pid, desc_pid, desc_ready) = (
        cancel_dir.join("leader.ready"),
        cancel_dir.join("trigger"),
        cancel_dir.join("leader.pid"),
        cancel_dir.join("desc.pid"),
        cancel_dir.join("desc.ready"),
    );
    let args = vec![
        "leader_descendant".to_string(),
        leader_pid.to_string_lossy().into_owned(),
        desc_pid.to_string_lossy().into_owned(),
        desc_ready.to_string_lossy().into_owned(),
        ready.to_string_lossy().into_owned(),
        trigger.to_string_lossy().into_owned(),
    ];
    let (stdio, stdout_read) = piped_stdio();
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &helper,
        &args,
        &cancel_dir,
        &simple_env(),
        Duration::from_secs(20),
        stdio,
    );
    let control = ExecControl::new();
    let worker_control = control.clone();
    let (rx, handle) = spawn_supervisor(registry.clone(), dispatch, spec, worker_control);
    wait_for_file(&ready, Duration::from_secs(5));
    let descendant = TestProcess::open(read_pid(&desc_pid));
    let leader = TestProcess::open(read_pid(&leader_pid));
    assert!(descendant.is_alive(), "descendant not alive before cancel");
    control.cancel();
    let run = await_supervisor(rx, handle, Duration::from_secs(6));
    assert_eq!(run.result.outcome, ExecOutcome::Cancelled);
    assert_reclaimed(&registry, dispatch, &run.result, "cancellation");
    assert!(
        descendant.wait_signaled(Duration::from_secs(3)),
        "cancellation left descendant alive"
    );
    assert!(
        leader.wait_signaled(Duration::from_secs(3)),
        "cancellation left leader alive"
    );
    let _ = stdout_read.close();
    println!(
        "H4C lifecycle-cancel: outcome={:?} cleanup={:?} elapsed_ms={} descendant_signaled=true",
        run.result.outcome,
        run.result.cleanup,
        run.result.duration.as_millis()
    );

    // Unresolved cleanup retains the lease with limits attached; after query
    // recovery the reclaimer releases it and a new execution succeeds.
    test_seams::reset_operation_counters();
    test_seams::arm_resource_policy(small_policy(9, MIB, None));
    // 32 MiB available -> 16 MiB ceiling.
    test_seams::arm_measurement_snapshot(exact_snapshot(32 * MIB));
    test_seams::arm_job_query_failure(5, usize::MAX);
    test_seams::arm_capture_setup_job();
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let unresolved_dir = root.join("unresolved");
    std::fs::create_dir_all(&unresolved_dir).expect("unresolved dir");
    let args = vec![
        "memory_alloc".to_string(),
        (24 * MIB).to_string(),
        "1".to_string(),
        "100".to_string(),
    ];
    let (stdio, stdout_read) = piped_stdio();
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &helper,
        &args,
        &unresolved_dir,
        &simple_env(),
        Duration::from_secs(10),
        stdio,
    );
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    assert_eq!(run.result.outcome, ExecOutcome::Exited(17));
    assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
    let custody_id = run.result.custody_id.expect("retained custody id");
    assert_eq!(test_seams::measurement_calls(), 1);
    let job_raw = test_seams::setup_job_raw().expect("setup job") as HANDLE;
    let info = query_job_extended_limits(job_raw).expect("query retained limits");
    assert_eq!(info.BasicLimitInformation.LimitFlags, expected_limit_flags());
    assert_eq!(info.BasicLimitInformation.ActiveProcessLimit, 9);
    assert_eq!(
        info.JobMemoryLimit,
        usize::try_from(16 * MIB).expect("ceiling fits usize")
    );
    let report = registry.status(custody_id).expect("retained report");
    assert_ne!(report.phase, CustodyPhase::Reclaimed);
    assert!(registry
        .resources()
        .iter()
        .any(|row| row.charged && row.report.dispatch_id == dispatch));
    println!(
        "H4C lifecycle-unresolved: outcome={:?} cleanup={:?} phase={:?} active_limit={} job_limit_bytes={}",
        run.result.outcome,
        run.result.cleanup,
        report.phase,
        info.BasicLimitInformation.ActiveProcessLimit,
        info.JobMemoryLimit
    );
    let _ = stdout_read.close();

    test_seams::clear_job_query_failure();
    let report = wait_for_phase(&registry, dispatch, CustodyPhase::Reclaimed);
    registry.acknowledge(report.custody_id);
    let deadline = Instant::now() + Duration::from_secs(3);
    while registry.resources().iter().any(|row| row.charged) {
        assert!(Instant::now() < deadline, "reclaimed custody stayed charged");
        thread::sleep(Duration::from_millis(2));
    }

    // Subsequent execution after successful settlement.
    test_seams::reset_operation_counters();
    test_seams::arm_measurement_snapshot(exact_snapshot(32 * MIB));
    let follow_dir = root.join("follow");
    std::fs::create_dir_all(&follow_dir).expect("follow dir");
    let dispatch = fresh_dispatch();
    let args = vec![
        "memory_alloc".to_string(),
        (4 * MIB).to_string(),
        "1".to_string(),
        "0".to_string(),
    ];
    let (stdio, stdout_read) = piped_stdio();
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &helper,
        &args,
        &follow_dir,
        &simple_env(),
        Duration::from_secs(10),
        stdio,
    );
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    let output = String::from_utf8_lossy(&read_pipe_to_eof(
        stdout_read.raw().expect("stdout raw"),
    ))
    .into_owned();
    let _ = stdout_read.close();
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0), "{output}");
    assert_reclaimed(&registry, dispatch, &run.result, "post-settlement execution");
    assert!(output.contains("ALLOC_TOTAL ok=1"), "{output}");
    assert_eq!(test_seams::measurement_calls(), 1);
    println!(
        "H4C lifecycle-post-settlement: outcome={:?} cleanup={:?} output={}",
        run.result.outcome, run.result.cleanup, output.trim()
    );
}

#[test]
fn candidate_policy_representative_workloads_are_bounded_and_measured() {
    let _fixture = fixture_guard();
    let helper = helper_exe();
    let root = temp_dir("h4c-workloads");
    let _cleanup = CleanupDir(root.clone());
    std::fs::create_dir_all(&root).expect("create root");
    let snapshot = measure_system_commit().expect("exact system commit query");
    let admitted = CANDIDATE_RESOURCE_POLICY
        .size(snapshot)
        .expect("candidate policy admitted on verification host");
    let limits = admitted.limits;
    assert_eq!(limits.active_process_limit, 256);
    let expected_job_limit = (snapshot.available_commit_bytes / 2).min(16 * 1024 * MIB);
    assert_eq!(limits.job_commit_limit, expected_job_limit);
    println!(
        "H4C candidate-policy: page_size={} commit_total_bytes={} commit_limit_bytes={} available_commit_bytes={} admission_floor={} job_commit_cap={} admitted_active={} admitted_job_commit={}",
        snapshot.page_size,
        snapshot.commit_total_bytes,
        snapshot.commit_limit_bytes,
        snapshot.available_commit_bytes,
        CANDIDATE_RESOURCE_POLICY.commit_admission_floor,
        CANDIDATE_RESOURCE_POLICY.job_commit_cap.map_or("none".to_string(), |v| v.to_string()),
        limits.active_process_limit,
        limits.job_commit_limit
    );

    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let bash = prepared_shell(ExecDialect::Bash);
    let pwsh = prepared_shell(ExecDialect::PowerShell7);

    let run_workload = |name: &str,
                            dialect: ExecDialect,
                            prepared: &PreparedShellEnv,
                            command: &str,
                            timeout: Duration,
                            check: &dyn Fn(&ExecResult, &JobSamples)| {
                                let cwd = root.join(name);
                                std::fs::create_dir_all(&cwd).expect("workload cwd");
                                let req = shell_request(prepared, command, cwd, timeout);
                                let dispatch = req.dispatch_id;
                                let started = Instant::now();
                                let (result, samples) =
                                    run_shell_sampled(&registry, &req, ExecControl::new());
                                let elapsed = started.elapsed();
                                assert_eq!(
                                    result.outcome,
                                    ExecOutcome::Exited(0),
                                    "{name}: {:?}\n{}",
                                    result.outcome,
                                    result.output.text
                                );
                                assert_captured_complete(&result, name);
                                assert_reclaimed(&registry, dispatch, &result, name);
                                assert!(
                                    samples.peak_active <= limits.active_process_limit,
                                    "{name}: {samples:?}"
                                );
                                assert!(
                                    samples.peak_job_commit <= limits.job_commit_limit,
                                    "{name}: {samples:?}"
                                );
                                check(&result, &samples);
                                println!(
                                    "H4C workload: name={name} dialect={dialect:?} admitted_active={} admitted_job_commit={} elapsed_ms={} peak_active={} peak_job_commit={} outcome={:?} cleanup={:?} failures=none",
                                    limits.active_process_limit,
                                    limits.job_commit_limit,
                                    elapsed.as_millis(),
                                    samples.peak_active,
                                    samples.peak_job_commit,
                                    result.outcome,
                                    result.cleanup
                                );
                            };

    // 1. Ordinary shell commands on both supported execution paths.
    run_workload(
        "ordinary-bash",
        ExecDialect::Bash,
        &bash,
        "printf 'h4c-ordinary-bash'; sleep 0.25",
        Duration::from_secs(15),
        &|result, _| assert!(result.output.text.contains("h4c-ordinary-bash")),
    );
    run_workload(
        "ordinary-pwsh",
        ExecDialect::PowerShell7,
        &pwsh,
        "[Console]::Out.Write('h4c-ordinary-pwsh'); Start-Sleep -Milliseconds 250",
        Duration::from_secs(15),
        &|result, _| assert!(result.output.text.contains("h4c-ordinary-pwsh")),
    );

    // 2. Parallel process creation: 16 children held concurrently.
    let parallel_cmd = shell_exit_command(
        ExecDialect::Bash,
        &helper_invocation(
            ExecDialect::Bash,
            &helper,
            &["process_spawn", "16", "500"],
        ),
    );
    run_workload(
        "parallel-16",
        ExecDialect::Bash,
        &bash,
        &parallel_cmd,
        Duration::from_secs(20),
        &|result, samples| {
            let total = output_line(&result.output.text, "SPAWN_TOTAL ");
            assert_eq!(token_u32(total, "ok"), 16, "{}", result.output.text);
            assert_eq!(token_u32(total, "fail"), 0, "{}", result.output.text);
            assert!(samples.peak_active >= 10, "{samples:?}");
        },
    );

    // 3. Bounded test execution using the existing built test binary.
    let current = std::env::current_exe().expect("current test executable");
    let test_cmd = format!(
        "{} --exact exec::windows::tests::resources::snapshot_arithmetic_rejects_zero_page_size_inconsistent_counters_and_overflow --test-threads=1; sleep 0.3",
        shell_quote(ExecDialect::Bash, &current.to_string_lossy())
    );
    run_workload(
        "test-execution",
        ExecDialect::Bash,
        &bash,
        &test_cmd,
        Duration::from_secs(20),
        &|result, _| {
            assert!(
                result.output.text.contains("1 passed"),
                "test execution output:\n{}",
                result.output.text
            )
        },
    );

    // 4. Moderate bounded memory workload: 8 x 32 MiB = 256 MiB.
    let memory_cmd = shell_exit_command(
        ExecDialect::Bash,
        &helper_invocation(
            ExecDialect::Bash,
            &helper,
            &[
                "memory_alloc",
                &(32 * MIB).to_string(),
                "8",
                "400",
            ],
        ),
    );
    run_workload(
        "moderate-memory-256mib",
        ExecDialect::Bash,
        &bash,
        &memory_cmd,
        Duration::from_secs(20),
        &|result, samples| {
            let total = output_line(&result.output.text, "ALLOC_TOTAL");
            assert_eq!(token_u32(total, "ok"), 8, "{}", result.output.text);
            assert_eq!(
                token_u32(total, "committed_bytes"),
                (256 * MIB) as u32,
                "{}",
                result.output.text
            );
            assert!(samples.peak_job_commit >= 256 * MIB, "{samples:?}");
        },
    );
}

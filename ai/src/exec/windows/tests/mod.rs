mod console;
mod joint;
mod launcher;
pub(crate) mod registered;
pub(super) mod stability;
mod transport;
mod support;
mod ownership;
mod prelaunch;
mod resources;
mod job_limits;
mod resource_verification;
mod supervision;
mod emergency;

use super::super::CustodyPhase;
use super::*;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::GetHandleInformation;
use windows_sys::Win32::System::Threading::CreateEventW;

// -----------------------------------------------------------------
// SE2b.1b native Windows process supervision tests
// -----------------------------------------------------------------

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, Arc, OnceLock};
use std::thread;
use windows_sys::Win32::Foundation::{ERROR_BROKEN_PIPE, WAIT_TIMEOUT};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::ReadFile;
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
};
use windows_sys::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
use windows_sys::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_QUOTA, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

use support::*;
pub(super) use support::{
    create_pipe_pair, fixture_guard, run_pipe_writer, with_pipe_client,
};

#[test]
fn panic_cleanup_helper_body() {
    let _fixture = fixture_guard();
    if std::env::var_os("GEV_SE2B1B_PANIC_CLEANUP").is_none() {
        return;
    }
    let exe = helper_exe();
    // Confirmed acquisition unwind with a secondary cleanup panic.
    {
        test_seams::arm_capture_spawn();
        test_seams::arm_panic_after_acquisition_success();
        test_seams::arm_cleanup_panic("secondary confirmed acquisition cleanup panic");
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir("isolated-confirmed-panic");
        let marker = dir.join("ran");
        let mut spec = make_spec(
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
            Duration::from_secs(5),
            test_child_stdio(),
        );
        let panic = catch_unwind(AssertUnwindSafe(|| {
            let _ = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
        }));
        let payload = panic.expect_err("confirmed acquisition panic must survive");
        assert!(
            test_payload_message(payload.as_ref()).contains("after confirmed acquisition success")
        );
        let captured = test_seams::captured_spawn().expect("captured spawn");
        assert!(!marker.exists());
        let report = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch retained");
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(handle_is_open(captured.process as HANDLE));
        assert!(handle_is_open(captured.job as HANDLE));
        let raw = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                0,
                captured.process_id,
            )
        };
        assert!(!raw.is_null(), "reopen suspended process for teardown");
        assert_ne!(unsafe { TerminateProcess(raw, 0x7fff_fffe) }, 0);
        assert!(wait_process_handle(raw, 2000).unwrap());
        close_manual(raw);
        let abandoned = registry.abandon(report.custody_id).expect("abandon");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
    }
    test_fixture_support::wait_reclaimers_idle();
    test_seams::reset_fixture_state();
    // Post-publication original panic preserved across a secondary
    // emergency-cleanup panic.
    {
        test_seams::arm_capture_spawn();
        test_seams::arm_cleanup_panic("original isolated publication panic");
        test_seams::arm_cleanup_panic("secondary isolated emergency panic");
        let registry = WindowsOwnershipRegistry::fixture();
        let dispatch = fresh_dispatch();
        let dir = temp_dir("isolated-publication-panic");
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
        let payload = panic.expect_err("publication cleanup panic must survive");
        assert!(
            test_payload_message(payload.as_ref()).contains("original isolated publication panic")
        );
        let captured = test_seams::captured_spawn().expect("captured spawn");
        let report = registry
            .status_for_dispatch(dispatch)
            .expect("dispatch retained");
        assert_eq!(report.phase, CustodyPhase::Failed);
        assert!(handle_is_open(captured.process as HANDLE));
        assert!(handle_is_open(captured.job as HANDLE));
        let abandoned = registry.abandon(report.custody_id).expect("abandon");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
    }
}

#[test]
fn restrictive_parent_helper_body() {
    let _fixture = fixture_guard();
    if std::env::var_os("GEV_SE2B1B_RESTRICTIVE_PARENT_JOB").is_none() {
        return;
    }
    reset_process_seams();
    let exe = helper_exe();
    let job = create_parent_limit_one_job();
    let current = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() };
    // SAFETY: both handles are valid; active limit 1 with this process
    // already charged makes CreateProcessW refuse creation with 1816.
    let assigned = unsafe { AssignProcessToJobObject(job.raw().expect("job raw"), current) };
    assert_ne!(assigned, 0, "assign current process to restrictive job");
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("restrictive-parent");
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
    let mut spec = make_spec(
        ExecutionId(dispatch.0),
        &exe,
        &args,
        &dir,
        &simple_env(),
        Duration::from_secs(2),
        test_child_stdio(),
    );
    let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
    assert!(
        matches!(run.result.outcome, ExecOutcome::SpawnFailed(_)),
        "restrictive parent must fail closed, got {:?}",
        run.result.outcome
    );
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
    assert!(!marker.exists(), "refused child must not run");
    let _ = job.close();
}

fn create_parent_limit_one_job() -> OwnedHandle {
    let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    let job = OwnedHandle::from_null_on_failure(raw).expect("create parent job");
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    info.BasicLimitInformation.ActiveProcessLimit = 1;
    let ok = unsafe {
        SetInformationJobObject(
            job.raw().expect("job raw"),
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    assert_ne!(ok, 0, "configure parent active-process limit");
    job
}

use std::ptr;

use windows_sys::Win32::Foundation::{
    GetHandleInformation, GetLastError, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_HANDLE, HANDLE,
    WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::JobObjects::{
    IsProcessInJob, JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
};
use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::Threading::{
    DeleteProcThreadAttributeList, GetExitCodeProcess, InitializeProcThreadAttributeList,
    ResumeThread, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
};

use super::handle::HandleIdentityProbe;

#[cfg(test)]
use super::{test_seams, tests};


const CLEANUP_EXIT_CODE: u32 = 1;

pub(super) struct ProcThreadAttributeList {
    storage: Vec<usize>,
    handles: Vec<HANDLE>,
    initialized: bool,
}

impl ProcThreadAttributeList {
    pub(super) fn new(handles: [HANDLE; 2]) -> Result<ProcThreadAttributeList, String> {
        #[cfg(test)]
        if let Some(code) = test_seams::take_attribute_list_failure() {
            return Err(format!(
                "attribute-list setup failed (Win32 error {code})"
            ));
        }
        let mut size = 0usize;
        // SAFETY: the sizing call uses a null list and a valid size pointer.
        let sized = unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut size) };
        // The documented sizing call is expected to fail with
        // ERROR_INSUFFICIENT_BUFFER and publish the required byte size.
        if sized != 0 {
            return Err("attribute-list sizing unexpectedly succeeded".to_string());
        }
        let sizing_error = unsafe { GetLastError() };
        if sizing_error != ERROR_INSUFFICIENT_BUFFER || size == 0 {
            return Err(format!(
                "attribute-list sizing failed (Win32 error {sizing_error})"
            ));
        }
        let words = (size + std::mem::size_of::<usize>() - 1) / std::mem::size_of::<usize>();
        let mut list = ProcThreadAttributeList {
            storage: vec![0usize; words],
            handles: handles.to_vec(),
            initialized: false,
        };
        let list_ptr = list.raw();
        // SAFETY: storage is an aligned, stable heap allocation of at least
        // the size returned by the sizing call and lives in this struct.
        let initialized = unsafe { InitializeProcThreadAttributeList(list_ptr, 1, 0, &mut size) };
        if initialized == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!(
                "attribute-list initialization failed (Win32 error {code})"
            ));
        }
        list.initialized = true;
        let handles_ptr = list.handles.as_ptr() as *const std::ffi::c_void;
        let handles_bytes = list.handles.len() * std::mem::size_of::<HANDLE>();
        // SAFETY: the attribute value pointer and byte length describe the
        // stable handle array owned by `list`; both out-pointers are null.
        let updated = unsafe {
            UpdateProcThreadAttribute(
                list_ptr,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles_ptr,
                handles_bytes,
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if updated == 0 {
            let code = unsafe { GetLastError() };
            list.delete();
            return Err(format!(
                "attribute-list handle-list update failed (Win32 error {code})"
            ));
        }
        Ok(list)
    }

    pub(super) fn raw(&mut self) -> *mut std::ffi::c_void {
        self.storage.as_mut_ptr() as *mut std::ffi::c_void
    }

    pub(super) fn delete(&mut self) {
        if self.initialized {
            // SAFETY: only an initialized list is deleted, once, and its
            // backing storage is still alive in this struct.
            unsafe { DeleteProcThreadAttributeList(self.raw()) };
            self.initialized = false;
        }
    }
}

impl Drop for ProcThreadAttributeList {
    fn drop(&mut self) {
        self.delete();
    }
}


/// Exact page counters returned by the system commit measurement API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SystemCommitCounters {
    pub(super) commit_total_pages: u64,
    pub(super) commit_limit_pages: u64,
    pub(super) page_size: u64,
}

/// Query exact system-wide commit totals and limit with `GetPerformanceInfo`.
/// The Win32 failure code is preserved; no fallback value is synthesized.
pub(super) fn query_system_commit() -> Result<SystemCommitCounters, u32> {
    #[cfg(test)]
    {
        test_seams::note_measurement_call();
        if let Some(code) = test_seams::take_measurement_failure() {
            return Err(code);
        }
        if let Some(counters) = test_seams::take_measurement_snapshot() {
            return Ok(counters);
        }
    }
    let mut info = PERFORMANCE_INFORMATION {
        cb: std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..PERFORMANCE_INFORMATION::default()
    };
    // SAFETY: `info` is a writable structure of the declared size and `cb`
    // matches its initialized length; no other pointer is passed.
    let ok = unsafe {
        GetPerformanceInfo(
            &mut info as *mut PERFORMANCE_INFORMATION,
            std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32,
        )
    };
    if ok != 0 {
        Ok(SystemCommitCounters {
            commit_total_pages: info.CommitTotal as u64,
            commit_limit_pages: info.CommitLimit as u64,
            page_size: info.PageSize as u64,
        })
    } else {
        Err(unsafe { GetLastError() })
    }
}

/// Apply one initialized extended Job Object limit structure. The Win32
/// failure code is preserved; no fallback limit is synthesized.
pub(super) fn set_job_extended_limits(
    job: HANDLE,
    info: &JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
) -> Result<(), u32> {
    // SAFETY: `job` is a checked owned handle and `info` is a valid
    // initialized structure of the declared length.
    let ok = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(unsafe { GetLastError() })
    }
}

/// Query the configured extended limits from a checked owned Job Object.
pub(super) fn query_job_extended_limits(
    job: HANDLE,
) -> Result<JOBOBJECT_EXTENDED_LIMIT_INFORMATION, u32> {
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    let mut returned = 0u32;
    // SAFETY: `job` is a checked owned handle and `info` is a writable
    // structure of the supplied size; `returned` is a valid optional pointer.
    let ok = unsafe {
        QueryInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &mut info as *mut _ as *mut std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            &mut returned,
        )
    };
    if ok != 0 {
        Ok(info)
    } else {
        Err(unsafe { GetLastError() })
    }
}

pub(super) fn query_job_active_processes(job: HANDLE) -> Result<u32, u32> {
    #[cfg(test)]
    test_seams::QUERY_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    #[cfg(test)]
    if let Some(error) = test_seams::take_job_query_failure() {
        return Err(error);
    }
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    let mut returned = 0u32;
    // SAFETY: `job` is a checked valid handle and `info` is a writable
    // structure of the supplied size; `returned` is a valid optional pointer.
    let ok = unsafe {
        QueryInformationJobObject(
            job,
            JobObjectBasicAccountingInformation,
            &mut info as *mut _ as *mut std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
            &mut returned,
        )
    };
    if ok != 0 {
        Ok(info.ActiveProcesses)
    } else {
        Err(unsafe { GetLastError() })
    }
}

pub(super) fn wait_process_handle(handle: HANDLE, timeout_ms: u32) -> Result<bool, u32> {
    // SAFETY: `handle` is a checked owned process handle value.
    match unsafe { WaitForSingleObject(handle, timeout_ms) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        WAIT_FAILED => Err(unsafe { GetLastError() }),
        _ => Err(unsafe { GetLastError() }),
    }
}

pub(super) fn exit_code_of_process(handle: HANDLE) -> Result<u32, u32> {
    #[cfg(test)]
    if test_seams::DENY_EXIT_CODE.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(5);
    }
    let mut code = 0u32;
    // SAFETY: `handle` is a validated process handle and `code` is writable.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
    if ok != 0 {
        Ok(code)
    } else {
        Err(unsafe { GetLastError() })
    }
}

pub(super) fn terminate_process_handle(handle: HANDLE) -> Result<(), u32> {
    #[cfg(test)]
    if test_seams::DENY_TERMINATE.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(5);
    }
    #[cfg(test)]
    test_seams::note_terminate_process_call();
    #[cfg(test)]
    tests::stability::stamp("terminate");
    // SAFETY: `handle` is the exact owned leader process handle, never a PID.
    let ok = unsafe { TerminateProcess(handle, CLEANUP_EXIT_CODE) };
    if ok != 0 {
        Ok(())
    } else {
        Err(unsafe { GetLastError() })
    }
}

pub(super) fn terminate_job_handle(job: HANDLE) -> Result<(), u32> {
    #[cfg(test)]
    test_seams::note_terminate_job_call();
    #[cfg(test)]
    tests::stability::stamp("terminate");
    // SAFETY: `job` is the exact owned private Job Object handle.
    let ok = unsafe { TerminateJobObject(job, CLEANUP_EXIT_CODE) };
    if ok != 0 {
        Ok(())
    } else {
        Err(unsafe { GetLastError() })
    }
}

pub(super) fn process_is_in_job(process: HANDLE, job: HANDLE) -> Result<bool, u32> {
    let mut in_job = 0i32;
    // SAFETY: both handles are checked owned handles and `in_job` is writable.
    let ok = unsafe { IsProcessInJob(process, job, &mut in_job) };
    if ok != 0 {
        Ok(in_job != 0)
    } else {
        Err(unsafe { GetLastError() })
    }
}

fn handle_is_valid(handle: HANDLE) -> bool {
    let mut flags = 0u32;
    // SAFETY: `handle` is a candidate handle value and `flags` is writable.
    unsafe { GetHandleInformation(handle, &mut flags) != 0 }
}

pub(super) fn probe_handle_identity(handle: HANDLE) -> HandleIdentityProbe {
    #[cfg(test)]
    if let Some(error) = test_seams::take_handle_probe_failure() {
        return if error == ERROR_INVALID_HANDLE {
            HandleIdentityProbe::InvalidHandle
        } else {
            HandleIdentityProbe::Inconclusive(error)
        };
    }
    if handle_is_valid(handle) {
        HandleIdentityProbe::Valid
    } else {
        // SAFETY: GetLastError has no preconditions.
        let code = unsafe { GetLastError() };
        if code == ERROR_INVALID_HANDLE {
            HandleIdentityProbe::InvalidHandle
        } else {
            HandleIdentityProbe::Inconclusive(code)
        }
    }
}

pub(super) fn call_resume_thread(thread: HANDLE) -> (u32, u32) {
    #[cfg(test)]
    {
        test_seams::note_resume_call();
        if let Some((raw, error)) = test_seams::take_forced_resume() {
            return (raw, error);
        }
    }
    // SAFETY: `thread` is the exact owned primary-thread handle.
    let raw = unsafe { ResumeThread(thread) };
    let error = if raw == u32::MAX {
        // Save the failure error immediately after the call.
        unsafe { GetLastError() }
    } else {
        0
    };
    (raw, error)
}

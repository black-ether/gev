use super::*;

pub(super) static NEXT_DISPATCH: AtomicU64 = AtomicU64::new(1);

pub(super) fn fresh_dispatch() -> DispatchId {
    DispatchId(NEXT_DISPATCH.fetch_add(1, Ordering::SeqCst))
}

pub(super) fn create_event_raw() -> HANDLE {
    // SAFETY: all optional out/attributes pointers are null; the call has
    // no other preconditions.
    let raw = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    assert!(!raw.is_null(), "CreateEventW failed");
    assert_ne!(raw, INVALID_HANDLE_VALUE);
    raw
}

pub(super) fn create_event_handle() -> OwnedHandle {
    OwnedHandle::from_null_on_failure(create_event_raw()).expect("valid event handle")
}

pub(super) fn handle_is_open(raw: HANDLE) -> bool {
    let mut flags = 0u32;
    // SAFETY: `raw` is a handle value under test and `flags` is a valid
    // writable pointer for the duration of the call.
    unsafe { GetHandleInformation(raw, &mut flags) != 0 }
}

pub(super) fn protect_handle(raw: HANDLE, protected: bool) {
    let mask = windows_sys::Win32::Foundation::HANDLE_FLAG_PROTECT_FROM_CLOSE;
    let ok = unsafe {
        windows_sys::Win32::Foundation::SetHandleInformation(
            raw,
            mask,
            if protected { mask } else { 0 },
        )
    };
    assert_ne!(ok, 0, "SetHandleInformation for close protection");
}

pub(super) fn wait_pre_resume_barrier_entered() {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !test_seams::pre_resume_barrier_entered() {
        assert!(Instant::now() < deadline, "pre-resume barrier not reached");
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub(super) fn write_outputs_ptr(outputs: *mut PROCESS_INFORMATION, process: HANDLE, thread: HANDLE) {
    // SAFETY: `outputs` points at the protected slot-owned
    // PROCESS_INFORMATION for the duration of the acquisition call.
    unsafe {
        *outputs = PROCESS_INFORMATION {
            hProcess: process,
            hThread: thread,
            dwProcessId: 0,
            dwThreadId: 0,
        };
    }
}

pub(super) fn close_manual(raw: HANDLE) {
    OwnedHandle::from_null_on_failure(raw)
        .expect("valid test handle")
        .close()
        .expect("manual cleanup");
}

pub(super) fn wait_for_phase(
    registry: &WindowsOwnershipRegistry,
    dispatch: DispatchId,
    phase: crate::exec::CustodyPhase,
) -> CustodyReport {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(report) = registry.status_for_dispatch(dispatch) {
            if report.phase == phase {
                return report;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for phase {phase:?}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub(super) static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

pub(super) static HELPER_EXE: OnceLock<PathBuf> = OnceLock::new();

pub(super) const HELPER_SOURCE: &str = r##"
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

type HANDLE = *mut core::ffi::c_void;
type BOOL = i32;

#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(attrs: *const core::ffi::c_void, name: *const u16) -> HANDLE;
    fn AssignProcessToJobObject(job: HANDLE, process: HANDLE) -> BOOL;
    fn OpenProcess(access: u32, inherit: BOOL, pid: u32) -> HANDLE;
    fn GetCurrentProcess() -> HANDLE;
    fn CreateEventW(attrs: *const core::ffi::c_void, manual: BOOL, initial: BOOL, name: *const u16) -> HANDLE;
    fn SetEvent(handle: HANDLE) -> BOOL;
    fn GetLastError() -> u32;
    fn VirtualAlloc(address: *mut core::ffi::c_void, size: usize, allocation_type: u32, protect: u32) -> *mut core::ffi::c_void;
    fn VirtualFree(address: *mut core::ffi::c_void, size: usize, free_type: u32) -> BOOL;
    fn GetConsoleWindow() -> HANDLE;
    fn GetConsoleCP() -> u32;
    fn GetConsoleOutputCP() -> u32;
    fn GetConsoleProcessList(processes: *mut u32, count: u32) -> u32;
    fn GetStdHandle(which: u32) -> HANDLE;
    fn GetFileType(handle: HANDLE) -> u32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *mut core::ffi::c_void,
        disposition: u32,
        flags: u32,
        template: HANDLE,
    ) -> HANDLE;
    fn CloseHandle(handle: HANDLE) -> BOOL;
}

fn write_atomic(path: &str, content: &str) {
    let tmp = format!("{path}.tmp");
    fs::write(&tmp, content).expect("write temp marker");
    fs::rename(&tmp, path).expect("publish marker");
}

fn wait_for_path(path: &str, timeout_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while !Path::new(path).exists() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(2));
    }
    true
}

fn run_files(pid_file: &str, ready_file: &str, sleep_ms: u64) {
    write_atomic(pid_file, &std::process::id().to_string());
    write_atomic(ready_file, "OK");
    thread::sleep(Duration::from_millis(sleep_ms));
}

fn console_open(name: &str) -> String {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0xC000_0000,
            0x0000_0007,
            ptr::null_mut(),
            3,
            0,
            ptr::null_mut(),
        )
    };
    if handle.is_null() || handle == (-1isize as HANDLE) {
        return format!("err:{}", unsafe { GetLastError() });
    }
    let kind = unsafe { GetFileType(handle) };
    unsafe { CloseHandle(handle); }
    format!("ok:ft={kind}")
}

fn console_std_type(which: u32) -> String {
    let handle = unsafe { GetStdHandle(which) };
    let kind = unsafe { GetFileType(handle) };
    format!("type={kind}")
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("merged") => {
            let mut stdin = Vec::new();
            assert_eq!(std::io::stdin().read_to_end(&mut stdin).unwrap(), 0);
            thread::sleep(Duration::from_millis(40));
            std::io::stdout().write_all(b"eof:stdout:sec").unwrap();
            std::io::stdout().flush().unwrap();
            std::io::stderr().write_all(b"ret:stderr").unwrap();
            std::process::exit(259);
        }
        Some("flood") => {
            let count: usize = args[2].parse().unwrap();
            let mut out = std::io::stdout().lock();
            for _ in 0..count {
                out.write_all(&[b'x'; 8192]).unwrap();
            }
            out.flush().unwrap();
        }
        Some("silent") => thread::sleep(Duration::from_millis(args[2].parse().unwrap())),
        Some("exit") => {
            let code: u32 = args[2].parse().unwrap();
            std::process::exit(code as i32);
        }
        Some("run") => {
            run_files(&args[2], &args[3], args[4].parse().unwrap());
            std::process::exit(0);
        }
        Some("marker_run") => {
            fs::write(&args[2], "RAN").expect("write marker");
            run_files(&args[3], &args[4], args[5].parse().unwrap());
            std::process::exit(0);
        }
        Some("descendant") => {
            run_files(&args[2], &args[3], args[4].parse().unwrap());
            std::process::exit(0);
        }
        Some("leader_descendant") => {
            let exe = std::env::current_exe().expect("current exe");
            let _child = Command::new(exe)
                .arg("descendant")
                .arg(&args[3])
                .arg(&args[4])
                .arg("30000")
                .spawn()
                .expect("spawn descendant");
            if !wait_for_path(&args[4], 5000) {
                std::process::exit(10);
            }
            write_atomic(&args[2], &std::process::id().to_string());
            write_atomic(&args[5], "OK");
            if !wait_for_path(&args[6], 10000) {
                std::process::exit(11);
            }
            std::process::exit(0);
        }
        Some("nested_job") => {
            let inner_job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if inner_job.is_null() {
                write_atomic(&args[5], "ERR create job");
                std::process::exit(90);
            }
            let exe = std::env::current_exe().expect("current exe");
            let child = Command::new(exe)
                .arg("descendant")
                .arg(&args[3])
                .arg(&args[4])
                .arg("30000")
                .spawn()
                .expect("spawn nested descendant");
            let desc_pid = child.id();
            if !wait_for_path(&args[4], 5000) {
                write_atomic(&args[5], "ERR desc ready");
                std::process::exit(91);
            }
            let desc_handle = unsafe {
                OpenProcess(0x0001 | 0x0100 | 0x1000, 0, desc_pid)
            };
            if desc_handle.is_null() {
                write_atomic(&args[5], "ERR open desc");
                std::process::exit(92);
            }
            let assigned = unsafe { AssignProcessToJobObject(inner_job, desc_handle) };
            if assigned == 0 {
                let error = unsafe { GetLastError() };
                write_atomic(&args[5], &format!("ERR assign {error}"));
                std::process::exit(93);
            }
            write_atomic(&args[2], &std::process::id().to_string());
            write_atomic(&args[5], "OK");
            thread::sleep(Duration::from_millis(30000));
            let _ = (inner_job, desc_handle);
            std::process::exit(0);
        }
        Some("process_spawn") => {
            let count: usize = args[2].parse().unwrap();
            let hold_ms: u64 = args[3].parse().unwrap();
            println!("SPAWN_BEGIN pid={}", std::process::id());
            let exe = std::env::current_exe().expect("current exe");
            let mut children = Vec::new();
            let mut ok = 0usize;
            let mut fail = 0usize;
            for index in 0..count {
                match Command::new(&exe)
                    .arg("silent")
                    .arg(hold_ms.to_string())
                    .spawn()
                {
                    Ok(child) => {
                        println!("SPAWN_OK index={index} pid={}", child.id());
                        children.push(child);
                        ok += 1;
                    }
                    Err(error) => {
                        println!(
                            "SPAWN_FAIL index={index} raw={:?} error={}",
                            error.raw_os_error(),
                            error
                        );
                        fail += 1;
                    }
                }
            }
            println!("SPAWN_TOTAL ok={ok} fail={fail}");
            let _ = std::io::stdout().flush();
            thread::sleep(Duration::from_millis(hold_ms));
            for mut child in children {
                if let Err(error) = child.wait() {
                    println!("SPAWN_WAIT_FAIL error={error}");
                }
            }
            println!("SPAWN_DONE");
            let _ = std::io::stdout().flush();
            std::process::exit(0);
        }
        Some("process_spawn_wait") => {
            let count: usize = args[2].parse().unwrap();
            let hold_ms: u64 = args[3].parse().unwrap();
            let ready = &args[4];
            let trigger = &args[5];
            write_atomic(ready, &std::process::id().to_string());
            if !wait_for_path(trigger, 10000) {
                std::process::exit(11);
            }
            println!("SPAWN_BEGIN pid={}", std::process::id());
            let exe = std::env::current_exe().expect("current exe");
            let mut children = Vec::new();
            let mut ok = 0usize;
            let mut fail = 0usize;
            for index in 0..count {
                match Command::new(&exe)
                    .arg("silent")
                    .arg(hold_ms.to_string())
                    .spawn()
                {
                    Ok(child) => {
                        println!("SPAWN_OK index={index} pid={}", child.id());
                        children.push(child);
                        ok += 1;
                    }
                    Err(error) => {
                        println!(
                            "SPAWN_FAIL index={index} raw={:?} error={}",
                            error.raw_os_error(),
                            error
                        );
                        fail += 1;
                    }
                }
            }
            println!("SPAWN_TOTAL ok={ok} fail={fail}");
            let _ = std::io::stdout().flush();
            thread::sleep(Duration::from_millis(hold_ms));
            for mut child in children {
                if let Err(error) = child.wait() {
                    println!("SPAWN_WAIT_FAIL error={error}");
                }
            }
            println!("SPAWN_DONE");
            let _ = std::io::stdout().flush();
            std::process::exit(0);
        }
        Some("nested_grandchildren") => {
            let attempts = &args[2];
            let hold_ms = &args[3];
            println!("GRAND_BEGIN leader_pid={}", std::process::id());
            let exe = std::env::current_exe().expect("current exe");
            let status = Command::new(&exe)
                .arg("inner_job_grandchildren")
                .arg(attempts)
                .arg(hold_ms)
                .status();
            match status {
                Ok(status) => println!("GRAND_LEADER_CHILD exit={:?}", status.code()),
                Err(error) => {
                    println!("GRAND_LEADER_CHILD_FAIL error={error}");
                    std::process::exit(92);
                }
            }
            println!("GRAND_DONE");
            let _ = std::io::stdout().flush();
            std::process::exit(0);
        }
        Some("inner_job_grandchildren") => {
            let attempts: usize = args[2].parse().unwrap();
            let hold_ms: u64 = args[3].parse().unwrap();
            println!("GRAND_CHILD_BEGIN pid={}", std::process::id());
            let inner_job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if inner_job.is_null() {
                println!("GRAND_CREATE_FAIL error={}", unsafe { GetLastError() });
                std::process::exit(90);
            }
            let current = unsafe { GetCurrentProcess() };
            if unsafe { AssignProcessToJobObject(inner_job, current) } == 0 {
                println!("GRAND_JOIN_FAIL error={}", unsafe { GetLastError() });
                std::process::exit(91);
            }
            println!("GRAND_JOIN ok");
            let exe = std::env::current_exe().expect("current exe");
            let mut children = Vec::new();
            let mut spawned = 0usize;
            let mut spawn_fail = 0usize;
            for index in 0..attempts {
                match Command::new(&exe)
                    .arg("silent")
                    .arg(hold_ms.to_string())
                    .spawn()
                {
                    Ok(child) => {
                        println!("GRAND_OK index={index} pid={}", child.id());
                        children.push(child);
                        spawned += 1;
                    }
                    Err(error) => {
                        println!(
                            "GRAND_FAIL index={index} raw={:?} error={}",
                            error.raw_os_error(),
                            error
                        );
                        spawn_fail += 1;
                    }
                }
            }
            println!("GRAND_TOTAL spawned={spawned} fail={spawn_fail}");
            let _ = std::io::stdout().flush();
            thread::sleep(Duration::from_millis(hold_ms));
            for mut child in children {
                let _ = child.wait();
            }
            println!("GRAND_CHILD_DONE");
            let _ = std::io::stdout().flush();
            std::process::exit(0);
        }
        Some("nested_limit") => {
            let attempts: usize = args[2].parse().unwrap();
            let hold_ms: u64 = args[3].parse().unwrap();
            println!("NESTED_BEGIN pid={}", std::process::id());
            let inner_job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if inner_job.is_null() {
                println!("NESTED_CREATE_FAIL error={}", unsafe { GetLastError() });
                std::process::exit(90);
            }
            let exe = std::env::current_exe().expect("current exe");
            let mut children = Vec::new();
            let mut spawned = 0usize;
            let mut spawn_fail = 0usize;
            let mut assigned = 0usize;
            let mut assign_fail = 0usize;
            for index in 0..attempts {
                match Command::new(&exe)
                    .arg("silent")
                    .arg(hold_ms.to_string())
                    .spawn()
                {
                    Ok(child) => {
                        let pid = child.id();
                        spawned += 1;
                        let handle = unsafe { OpenProcess(0x0001 | 0x0100 | 0x1000, 0, pid) };
                        if handle.is_null() {
                            println!(
                                "NESTED_ASSIGN_FAIL index={index} pid={pid} error=open:{}",
                                unsafe { GetLastError() }
                            );
                            assign_fail += 1;
                        } else {
                            let ok = unsafe { AssignProcessToJobObject(inner_job, handle) };
                            if ok == 0 {
                                println!(
                                    "NESTED_ASSIGN_FAIL index={index} pid={pid} error={}",
                                    unsafe { GetLastError() }
                                );
                                assign_fail += 1;
                            } else {
                                println!("NESTED_OK index={index} pid={pid}");
                                assigned += 1;
                            }
                            unsafe { CloseHandle(handle) };
                        }
                        children.push(child);
                    }
                    Err(error) => {
                        println!(
                            "NESTED_SPAWN_FAIL index={index} raw={:?} error={}",
                            error.raw_os_error(),
                            error
                        );
                        spawn_fail += 1;
                    }
                }
            }
            println!(
                "NESTED_TOTAL spawned={spawned} spawn_fail={spawn_fail} assigned={assigned} assign_fail={assign_fail}"
            );
            let _ = std::io::stdout().flush();
            thread::sleep(Duration::from_millis(hold_ms));
            for mut child in children {
                let _ = child.wait();
            }
            println!("NESTED_DONE");
            let _ = std::io::stdout().flush();
            std::process::exit(0);
        }
        Some("memory_alloc") => {
            let chunk: usize = args[2].parse().unwrap();
            let attempts: usize = args[3].parse().unwrap();
            let hold_ms: u64 = args[4].parse().unwrap();
            println!(
                "ALLOC_BEGIN pid={} chunk_bytes={} attempts={}",
                std::process::id(),
                chunk,
                attempts
            );
            let mut allocations: Vec<*mut core::ffi::c_void> = Vec::new();
            let mut ok = 0usize;
            let mut fail_at: Option<usize> = None;
            let mut fail_error: Option<u32> = None;
            for index in 0..attempts {
                let ptr = unsafe {
                    VirtualAlloc(ptr::null_mut(), chunk, 0x1000 | 0x2000, 0x04)
                };
                if ptr.is_null() {
                    let error = unsafe { GetLastError() };
                    println!("ALLOC_FAIL index={index} error={error}");
                    fail_at = Some(index);
                    fail_error = Some(error);
                    break;
                }
                // Touch the first and last page so the allocation is real.
                unsafe {
                    *(ptr as *mut u8) = 1;
                    *((ptr as *mut u8).add(chunk - 1)) = 1;
                }
                println!("ALLOC_OK index={index} ptr=0x{:X}", ptr as usize);
                allocations.push(ptr);
                ok += 1;
            }
            println!(
                "ALLOC_TOTAL ok={ok} committed_bytes={} fail_at={:?} fail_error={:?}",
                ok.saturating_mul(chunk),
                fail_at,
                fail_error
            );
            let _ = std::io::stdout().flush();
            thread::sleep(Duration::from_millis(hold_ms));
            for ptr in allocations {
                unsafe {
                    VirtualFree(ptr, 0, 0x8000);
                }
            }
            println!("ALLOC_END");
            let _ = std::io::stdout().flush();
            std::process::exit(if fail_at.is_some() { 17 } else { 0 });
        }
        Some("memory_parent") => {
            let count: usize = args[2].parse().unwrap();
            let chunk: usize = args[3].parse().unwrap();
            let hold_ms: u64 = args[4].parse().unwrap();
            println!(
                "TREE_BEGIN pid={} children={} chunk_bytes={}",
                std::process::id(),
                count,
                chunk
            );
            let exe = std::env::current_exe().expect("current exe");
            let mut children = Vec::new();
            for index in 0..count {
                match Command::new(&exe)
                    .arg("memory_alloc")
                    .arg(chunk.to_string())
                    .arg("1")
                    .arg(hold_ms.to_string())
                    .spawn()
                {
                    Ok(child) => {
                        println!("TREE_SPAWN_OK index={index} pid={}", child.id());
                        children.push((index, child));
                    }
                    Err(error) => {
                        println!(
                            "TREE_SPAWN_FAIL index={index} raw={:?} error={}",
                            error.raw_os_error(),
                            error
                        );
                    }
                }
            }
            for (index, mut child) in children {
                match child.wait() {
                    Ok(status) => println!(
                        "TREE_WAIT index={index} success={} code={:?}",
                        status.success(),
                        status.code()
                    ),
                    Err(error) => println!("TREE_WAIT_FAIL index={index} error={error}"),
                }
            }
            println!("TREE_DONE");
            let _ = std::io::stdout().flush();
            std::process::exit(0);
        }
        Some("console_hold") => {
            let ready = &args[2];
            let hold_ms: u64 = args[3].parse().unwrap();
            let hwnd = unsafe { GetConsoleWindow() };
            let mut processes = [0u32; 16];
            let process_count = unsafe {
                GetConsoleProcessList(processes.as_mut_ptr(), processes.len() as u32)
            };
            let open = console_open("CONOUT$");
            println!(
                "CONSOLE_HOLD_BEGIN pid={} window={} console_process_count={process_count} open_conout={open}",
                std::process::id(),
                if hwnd.is_null() {
                    "none".to_string()
                } else {
                    format!("0x{:X}", hwnd as usize)
                }
            );
            let _ = std::io::stdout().flush();
            write_atomic(ready, "OK");
            thread::sleep(Duration::from_millis(hold_ms));
            println!("CONSOLE_HOLD_END");
            let _ = std::io::stdout().flush();
            std::process::exit(0);
        }
        Some("console_probe") => {
            let hwnd = unsafe { GetConsoleWindow() };
            let mut processes = [0u32; 16];
            let process_count = unsafe {
                GetConsoleProcessList(processes.as_mut_ptr(), processes.len() as u32)
            };
            let cp_in = unsafe { GetConsoleCP() };
            let cp_out = unsafe { GetConsoleOutputCP() };
            let mut stdin_bytes = Vec::new();
            let eof = std::io::stdin().read_to_end(&mut stdin_bytes).is_ok();
            println!("CONSOLE_BEGIN");
            println!(
                "get_console_window={}",
                if hwnd.is_null() {
                    "none".to_string()
                } else {
                    format!("0x{:X}", hwnd as usize)
                }
            );
            println!("console_code_page_in={cp_in}");
            println!("console_code_page_out={cp_out}");
            println!("open_conin={}", console_open("CONIN$"));
            println!("open_conout={}", console_open("CONOUT$"));
            println!("console_process_count={process_count}");
            println!("stdin={}", console_std_type((-10i32) as u32));
            println!("stdout={}", console_std_type((-11i32) as u32));
            println!("stderr={}", console_std_type((-12i32) as u32));
            println!("stdin_bytes={}", stdin_bytes.len());
            println!("eof={}", if eof { "yes" } else { "no" });
            eprintln!("CONSOLE_STDERR");
            println!("CONSOLE_END");
            std::process::exit(0);
        }
        Some("inheritance") => {
            let event_handle: usize = args[2].parse().unwrap();
            let token = &args[3];
            let ready = &args[4];
            let trigger = &args[5];
            let mut stdin_bytes = Vec::new();
            let stdin_ok = matches!(std::io::stdin().read_to_end(&mut stdin_bytes), Ok(0));
            let env_ok = std::env::var("GEV_TEST_TOKEN").ok().as_deref() == Some(token.as_str());
            let path_absent = std::env::var_os("PATH").is_none();
            let mut out = String::new();
            if stdin_ok { out.push_str("EOF_OK\n"); } else { out.push_str("EOF_BAD\n"); }
            if env_ok { out.push_str("ENV_OK\n"); } else { out.push_str("ENV_BAD\n"); }
            if path_absent { out.push_str("PATH_ABSENT\n"); } else { out.push_str("PATH_PRESENT\n"); }
            out.push_str("STDOUT_OK\n");
            let set_result = unsafe { SetEvent(event_handle as HANDLE) };
            if set_result == 0 {
                out.push_str("EVENT_NOT_INHERITED\n");
            } else {
                out.push_str("EVENT_LEAKED\n");
            }
            let mut stdout = std::io::stdout();
            stdout.write_all(out.as_bytes()).expect("write stdout");
            stdout.flush().expect("flush stdout");
            let mut stderr = std::io::stderr();
            stderr.write_all(b"STDERR_OK\n").expect("write stderr");
            stderr.flush().expect("flush stderr");
            write_atomic(ready, "OK");
            if !wait_for_path(trigger, 10000) {
                std::process::exit(12);
            }
            std::process::exit(0);
        }
        _ => std::process::exit(2),
    }
}
"##;

pub(super) fn create_unique_temp_dir(prefix: &str) -> PathBuf {
    loop {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}-{}",
            std::process::id(),
            nanos,
            NEXT_TEMP.fetch_add(1, Ordering::SeqCst)
        ));
        match fs::create_dir(&dir) {
            Ok(()) => return dir,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("create unique test temp dir failed: {error}"),
        }
    }
}

pub(super) fn helper_exe() -> PathBuf {
    HELPER_EXE
        .get_or_init(|| {
            let dir = create_unique_temp_dir("gev-se2b1b-helper");
            let source = dir.join("helper.rs");
            let binary = dir.join("helper.exe");
            fs::write(&source, HELPER_SOURCE).expect("write helper source");
            let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
            let output = Command::new(rustc)
                .arg("--edition=2021")
                .arg("-O")
                .arg(&source)
                .arg("-o")
                .arg(&binary)
                .output()
                .expect("run rustc for helper");
            assert!(
                output.status.success(),
                "helper compile failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            binary
        })
        .clone()
}

pub(super) fn temp_dir(tag: &str) -> PathBuf {
    create_unique_temp_dir(&format!("gev-se2b1b-{tag}"))
}

pub(super) fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '"')) {
        return arg.to_string();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..=backslashes * 2 {
                    quoted.push('\\');
                }
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    quoted.push('\\');
                }
                backslashes = 0;
                quoted.push(ch);
            }
        }
    }
    for _ in 0..backslashes {
        quoted.push('\\');
    }
    quoted.push('"');
    quoted
}

pub(super) fn command_line(exe: &Path, args: &[String]) -> Vec<u16> {
    let mut text = quote_arg(&exe.to_string_lossy());
    for arg in args {
        text.push(' ');
        text.push_str(&quote_arg(arg));
    }
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(super) fn environment_block(entries: &[(&str, &str)]) -> Vec<u16> {
    let mut block = Vec::new();
    for (key, value) in entries {
        let entry = format!("{key}={value}");
        block.extend(entry.encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

pub(in crate::exec::windows) fn create_pipe_pair() -> (OwnedHandle, OwnedHandle) {
    let mut read = ptr::null_mut();
    let mut write = ptr::null_mut();
    // SAFETY: both output pointers are valid and attributes are null.
    let ok = unsafe { CreatePipe(&mut read, &mut write, ptr::null(), 0) };
    assert_ne!(ok, 0, "CreatePipe failed");
    (
        OwnedHandle::from_null_on_failure(read).expect("valid pipe read handle"),
        OwnedHandle::from_null_on_failure(write).expect("valid pipe write handle"),
    )
}

// Separate process competing for the first connection. Use the accepted
// registered supervisor and its own independent stdio for the witness.
pub(in crate::exec::windows) fn with_pipe_client(name: &str, check: impl FnOnce(u32)) {
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("foreign-pipe-client");
    let (stdin, input) = create_pipe_pair();
    let (output, stdout) = create_pipe_pair();
    input.close().unwrap();
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &std::env::current_exe().unwrap(),
        &["--exact".into(), "exec::windows::reader::tests::native_foreign_first_client".into()],
        &dir,
        &[("GEV_TEST_PIPE_CLIENT", name)],
        Duration::from_secs(8),
        WindowsChildStdio::new(stdin, stdout),
    );
    let (rx, worker) = spawn_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
    let pid = read_pid(&dir.join("ready"));
    check(pid);
    fs::write(dir.join("release"), "done").unwrap();
    let run = await_supervisor(rx, worker, Duration::from_secs(5));
    output.close().unwrap();
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
}

// The helper writes less than one pipe buffer. Finish process-only
// supervision before starting any reads.
pub(in crate::exec::windows) fn run_pipe_writer(lease: &mut reader::ReaderLease, excluded: HANDLE) {
    let registry = Arc::new(WindowsOwnershipRegistry::fixture());
    let dispatch = fresh_dispatch();
    let dir = temp_dir("named-writer");
    let trigger = dir.join("trigger");
    fs::write(&trigger, "go").unwrap();
    let args = [
        "inheritance".into(),
        (excluded as usize).to_string(),
        "pipe".into(),
        dir.join("ready").to_string_lossy().into_owned(),
        trigger.to_string_lossy().into_owned(),
    ];
    let (stdin, input) = create_pipe_pair();
    input.close().unwrap();
    let spec = make_spec(
        ExecutionId(dispatch.0),
        &helper_exe(),
        &args,
        &dir,
        &[("GEV_TEST_TOKEN", "pipe")],
        Duration::from_secs(4),
        WindowsChildStdio::new(stdin, lease.take_writer().unwrap()),
    );
    let run = run_supervisor(registry, dispatch, spec, ExecControl::new());
    assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
    assert_eq!(run.result.cleanup, CleanupStatus::Complete);
}

pub(super) fn test_child_stdio() -> WindowsChildStdio {
    let (stdin_read, stdin_write) = create_pipe_pair();
    let (stdout_read, stdout_write) = create_pipe_pair();
    let _ = stdin_write.close();
    let _ = stdout_read.close();
    WindowsChildStdio::new(stdin_read, stdout_write)
}

pub(super) fn suspended_process_for_test(
    registry: &WindowsOwnershipRegistry,
    dispatch: DispatchId,
    cwd: &Path,
    job: OwnedHandle,
) -> PublishedProcess {
    suspended_with_stdio(registry, dispatch, cwd, job, test_child_stdio())
}

pub(super) fn suspended_with_stdio(
    registry: &WindowsOwnershipRegistry,
    dispatch: DispatchId,
    cwd: &Path,
    job: OwnedHandle,
    stdio: WindowsChildStdio,
) -> PublishedProcess {
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(dispatch.0), ExecControl::new())
        .expect("reserve suspended test process");
    let slot = pre.arm_process_output_slot_with_setup(job, stdio);
    let exe = helper_exe();
    let exe_wide = validate_absolute_path(&exe).expect("absolute helper path");
    let cwd_wide = validate_absolute_path(cwd).expect("absolute cwd");
    let mut command = command_line(&exe, &["exit".to_string(), "0".to_string()]);
    let environment = environment_block(&simple_env());
    let mut startup = STARTUPINFOW::default();
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    slot.acquire_process(|outputs| unsafe {
        CreateProcessW(
            exe_wide.as_ptr(),
            command.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            cwd_wide.as_ptr(),
            &startup,
            outputs,
        ) != 0
    })
    .expect("suspended native process")
}

pub(super) fn make_spec(
    execution_id: ExecutionId,
    exe: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(&str, &str)],
    timeout: Duration,
    stdio: WindowsChildStdio,
) -> WindowsProcessSpec {
    WindowsProcessSpec {
        execution_id,
        application: exe.to_path_buf(),
        command_line: command_line(exe, args),
        cwd: cwd.to_path_buf(),
        environment_block: environment_block(env),
        timeout,
        timeout_clamped: false,
        stdio: Some(stdio),
    }
}

pub(super) fn spawn_supervisor(
    registry: Arc<WindowsOwnershipRegistry>,
    dispatch: DispatchId,
    mut spec: WindowsProcessSpec,
    control: ExecControl,
) -> (mpsc::Receiver<WindowsProcessRun>, thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    let worker = test_fixture_support::SupervisorGuard::enter(control.clone());
    let handle = thread::Builder::new()
        .name("gev-windows-test-supervisor".to_string())
        .spawn(move || {
            let _worker = worker;
            let run = execute_process(&registry, dispatch, &mut spec, control);
            let _ = tx.send(run);
            drop(registry);
        })
        .expect("spawn supervisor thread");
    (rx, handle)
}

pub(super) fn await_supervisor(
    rx: mpsc::Receiver<WindowsProcessRun>,
    handle: thread::JoinHandle<()>,
    bound: Duration,
) -> WindowsProcessRun {
    let run = rx
        .recv_timeout(bound)
        .expect("supervisor did not return within watchdog bound");
    handle.join().expect("supervisor thread panicked");
    run
}

pub(super) fn run_supervisor(
    registry: Arc<WindowsOwnershipRegistry>,
    dispatch: DispatchId,
    spec: WindowsProcessSpec,
    control: ExecControl,
) -> WindowsProcessRun {
    let (rx, handle) = spawn_supervisor(registry, dispatch, spec, control);
    await_supervisor(rx, handle, Duration::from_secs(6))
}

pub(super) fn wait_for_file(path: &Path, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(content) = fs::read_to_string(path) {
            if !content.is_empty() {
                return content;
            }
        }
        assert!(Instant::now() < deadline, "timed out waiting for {path:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub(super) fn read_pid(path: &Path) -> u32 {
    wait_for_file(path, Duration::from_secs(3))
        .trim()
        .parse()
        .expect("valid pid file")
}

pub(super) struct TestProcess {
    pub(super) handle: Option<OwnedHandle>,
}

impl TestProcess {
    pub(super) fn open(pid: u32) -> TestProcess {
        // SAFETY: test-only open by reported PID; no supervisor retargeting.
        let raw = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE
                    | PROCESS_QUERY_LIMITED_INFORMATION
                    | PROCESS_TERMINATE
                    | PROCESS_SET_QUOTA,
                0,
                pid,
            )
        };
        let handle = OwnedHandle::from_null_on_failure(raw)
            .expect("OpenProcess for retained test handle");
        TestProcess {
            handle: Some(handle),
        }
    }

    pub(super) fn raw(&self) -> HANDLE {
        self.handle
            .as_ref()
            .expect("handle held")
            .raw()
            .expect("raw")
    }

    pub(super) fn is_alive(&self) -> bool {
        // SAFETY: handle is valid while retained by this test.
        unsafe { WaitForSingleObject(self.raw(), 0) == WAIT_TIMEOUT }
    }

    pub(super) fn wait_signaled(&self, timeout: Duration) -> bool {
        let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
        // SAFETY: handle is valid while retained by this test.
        unsafe { WaitForSingleObject(self.raw(), ms) == WAIT_OBJECT_0 }
    }
}

impl Drop for TestProcess {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            if let Some(raw) = handle.raw() {
                // SAFETY: test cleanup of a retained helper handle.
                unsafe {
                    TerminateProcess(raw, 0x7fff_ffff);
                }
            }
            let _ = handle.close();
        }
    }
}

pub(super) fn wait_captured_spawn(timeout: Duration) -> test_seams::CapturedSpawn {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(captured) = test_seams::captured_spawn() {
            return captured;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for captured spawn"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub(super) fn read_pipe_to_eof(handle: HANDLE) -> Vec<u8> {
    let mut all = Vec::new();
    let mut buffer = [0u8; 512];
    loop {
        let mut read = 0u32;
        // SAFETY: handle is a valid pipe read handle and buffer is writable.
        let ok = unsafe {
            ReadFile(
                handle,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut read,
                ptr::null_mut(),
            )
        };
        if ok != 0 {
            all.extend_from_slice(&buffer[..read as usize]);
            if read == 0 {
                return all;
            }
        } else {
            let error = unsafe { GetLastError() };
            if error == ERROR_BROKEN_PIPE {
                return all;
            }
            panic!("ReadFile failed with Win32 error {error}");
        }
    }
}

pub(super) fn simple_env() -> Vec<(&'static str, &'static str)> {
    vec![("GEV_TEST_TOKEN", "se2b1b")]
}

pub(super) fn reset_process_seams() {
    test_seams::reset_operation_counters();
    test_seams::clear_job_query_failure();
    let _ = test_seams::take_forced_resume();
    let _ = test_seams::take_assignment_unknown();
    let _ = test_seams::take_assignment_failure();
    test_seams::reset_pre_resume_barrier();
}

/// Contract for normal leader exits under the hidden-console creation policy:
/// Windows may still have one live console-host job member at the first
/// settlement poll, so zero or one pre-proof `TerminateJobObject` is allowed.
/// Whenever one occurred it must have observed the signalled leader, a
/// concrete nonempty active count, confirmed assignment and no query error;
/// no additional or post-proof termination is permitted.
pub(super) fn assert_normal_exit_job_termination_contract(context: &str) {
    let calls = test_seams::terminate_job_calls();
    let observations = test_seams::job_termination_observations();
    assert_eq!(
        observations.len(),
        calls,
        "{context}: every job termination must have one observed accounting state: {observations:?}"
    );
    assert!(
        calls <= 1,
        "{context}: at most one pre-proof job termination permitted, observed {calls}: {observations:?}"
    );
    if calls == 1 {
        let observation = &observations[0];
        let mut leader_signaled = None;
        let mut active: Option<u32> = None;
        let mut active_seen = false;
        let mut assignment = None;
        let mut query_error = None;
        for part in observation.split_whitespace() {
            if let Some(value) = part.strip_prefix("leader_signaled=") {
                leader_signaled = Some(match value {
                    "true" => true,
                    "false" => false,
                    other => panic!("{context}: malformed leader_signaled={other}: {observation}"),
                });
            } else if let Some(value) = part.strip_prefix("active=") {
                active_seen = true;
                active = value
                    .strip_prefix("Some(")
                    .and_then(|value| value.strip_suffix(')'))
                    .and_then(|value| value.parse::<u32>().ok());
            } else if let Some(value) = part.strip_prefix("assignment=") {
                assignment = Some(value);
            } else if let Some(value) = part.strip_prefix("query_error=") {
                query_error = Some(value);
            }
        }
        assert_eq!(
            leader_signaled,
            Some(true),
            "{context}: termination before leader exit is not the normal-exit contract: {observation}"
        );
        assert!(
            active_seen && active.is_some_and(|count| count > 0),
            "{context}: termination requires an observed live job member: {observation}"
        );
        assert_eq!(
            assignment,
            Some("Confirmed"),
            "{context}: normal-exit termination requires confirmed assignment: {observation}"
        );
        assert_eq!(
            query_error,
            Some("None"),
            "{context}: normal-exit termination requires a successful accounting query: {observation}"
        );
    }
}

/// Serialize fixtures that share process-wide seams and counters. The
/// guard is held for the whole test, preserving concurrency inside each
/// test between its supervisor/observer threads and the test thread.
pub(in crate::exec::windows) struct FixtureGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Drop for FixtureGuard {
    fn drop(&mut self) {
        let panicking = thread::panicking();
        test_fixture_support::cancel_active_supervisors();
        test_seams::release_pre_resume_barrier();
        if !test_fixture_support::wait_workers_idle() {
            // Emergency teardown of blocking seams only; the next fixture
            // still performs the full reset only after workers finish.
            test_seams::reset_blocking_faults_for_teardown();
            test_fixture_support::cancel_active_supervisors();
            test_seams::release_pre_resume_barrier();
            let idle = test_fixture_support::wait_workers_idle();
            if !panicking {
                assert!(idle, "Windows workers did not finish before fixture release");
            }
        }
    }
}

pub(super) static FIXTURE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(in crate::exec::windows) fn fixture_guard() -> FixtureGuard {
    let guard = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert!(
        test_fixture_support::wait_workers_idle(),
        "previous Windows workers did not finish before fixture reset"
    );
    test_seams::reset_fixture_state();
    FixtureGuard { _lock: guard }
}

pub(super) fn test_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

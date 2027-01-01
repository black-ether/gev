// Shared test-only observations for the SE2-H2a console/GUI probe fixtures.
// Compiled into the standalone helpers with rustc; no repository dependencies.

use std::ffi::{c_void, OsStr};
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

type Handle = *mut c_void;
type Dword = u32;

const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
const STD_INPUT_HANDLE: Dword = -10i32 as Dword;
const STD_OUTPUT_HANDLE: Dword = -11i32 as Dword;
const STD_ERROR_HANDLE: Dword = -12i32 as Dword;
const GENERIC_READ_WRITE: Dword = 0xC000_0000;
const FILE_SHARE_READ_WRITE: Dword = 0x0000_0007;
const OPEN_EXISTING: Dword = 3;

#[link(name = "kernel32")]
extern "system" {
    fn GetConsoleWindow() -> Handle;
    fn GetConsoleCP() -> Dword;
    fn GetConsoleOutputCP() -> Dword;
    fn GetStdHandle(which: Dword) -> Handle;
    fn GetFileType(handle: Handle) -> Dword;
    fn GetConsoleMode(handle: Handle, mode: *mut Dword) -> i32;
    fn CreateFileW(
        name: *const u16,
        access: Dword,
        share: Dword,
        security: *mut c_void,
        disposition: Dword,
        flags: Dword,
        template: Handle,
    ) -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
    fn SetConsoleCtrlHandler(
        handler: Option<unsafe extern "system" fn(Dword) -> i32>,
        add: i32,
    ) -> i32;
    fn GenerateConsoleCtrlEvent(event: Dword, group: Dword) -> i32;
    fn GetLastError() -> Dword;
    fn SetLastError(error: Dword);
    fn Sleep(milliseconds: Dword);
    fn GetCurrentProcessId() -> Dword;
    fn GetConsoleProcessList(processes: *mut Dword, count: Dword) -> Dword;
}

static CONTROL_EVENT: AtomicI32 = AtomicI32::new(-1);

unsafe extern "system" fn control_handler(event: Dword) -> i32 {
    CONTROL_EVENT.store(event as i32, Ordering::SeqCst);
    1
}

fn handle_text(handle: Handle) -> String {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        "none".to_string()
    } else {
        format!("0x{:X}", handle as usize)
    }
}

fn wide(name: &str) -> Vec<u16> {
    OsStr::new(name).encode_wide().chain([0]).collect()
}

fn cp_result(get: unsafe extern "system" fn() -> Dword) -> String {
    unsafe { SetLastError(0) };
    let value = unsafe { get() };
    if value == 0 {
        format!("err:{}", unsafe { GetLastError() })
    } else {
        value.to_string()
    }
}

fn mode_result(which: Dword) -> String {
    let handle = unsafe { GetStdHandle(which) };
    let mut mode = 0;
    unsafe { SetLastError(0) };
    let ok = unsafe { GetConsoleMode(handle, &mut mode) };
    if ok == 0 {
        format!("err:{}", unsafe { GetLastError() })
    } else {
        format!("0x{mode:X}")
    }
}

fn open_console_device(name: &str) -> String {
    let name = wide(name);
    unsafe { SetLastError(0) };
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ_WRITE,
            FILE_SHARE_READ_WRITE,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return format!("err:{}", unsafe { GetLastError() });
    }
    let kind = unsafe { GetFileType(handle) };
    unsafe { CloseHandle(handle) };
    format!("ok:ft={kind}")
}

fn console_process_count() -> String {
    let mut processes = vec![0u32; 16];
    loop {
        unsafe { SetLastError(0) };
        let count =
            unsafe { GetConsoleProcessList(processes.as_mut_ptr(), processes.len() as Dword) };
        if count == 0 {
            return format!("err:{}", unsafe { GetLastError() });
        }
        if count as usize <= processes.len() {
            return count.to_string();
        }
        // GetConsoleProcessList returns the required entry count when the
        // buffer is too small; resize and query again so large shared
        // consoles still report their real numeric count.
        processes.resize(count as usize, 0);
    }
}

fn std_type(which: Dword) -> String {
    let handle = unsafe { GetStdHandle(which) };
    unsafe { SetLastError(0) };
    let kind = unsafe { GetFileType(handle) };
    let error = unsafe { GetLastError() };
    format!("handle={} type={} err={}", handle_text(handle), kind, error)
}

/// Structured API/console observations, one `key=value` pair per line.
pub fn observations(parent_kind: &str, policy: &str, tag: &str) -> Vec<(String, String)> {
    let hwnd = unsafe { GetConsoleWindow() };
    vec![
        ("pid".into(), unsafe { GetCurrentProcessId() }.to_string()),
        ("tag".into(), tag.to_string()),
        ("parent".into(), parent_kind.to_string()),
        ("policy".into(), policy.to_string()),
        (
            "get_console_window".into(),
            if hwnd.is_null() {
                "none".to_string()
            } else {
                format!("0x{:X}", hwnd as usize)
            },
        ),
        ("console_code_page_in".into(), cp_result(GetConsoleCP)),
        (
            "console_code_page_out".into(),
            cp_result(GetConsoleOutputCP),
        ),
        ("console_mode_stdin".into(), mode_result(STD_INPUT_HANDLE)),
        ("console_mode_stdout".into(), mode_result(STD_OUTPUT_HANDLE)),
        ("console_mode_stderr".into(), mode_result(STD_ERROR_HANDLE)),
        ("open_conin".into(), open_console_device("CONIN$")),
        ("open_conout".into(), open_console_device("CONOUT$")),
        ("console_process_count".into(), console_process_count()),
        ("stdin".into(), std_type(STD_INPUT_HANDLE)),
        ("stdout".into(), std_type(STD_OUTPUT_HANDLE)),
        ("stderr".into(), std_type(STD_ERROR_HANDLE)),
    ]
}

pub fn emit_observations(prefix: &str, rows: &[(String, String)]) {
    for (key, value) in rows {
        println!("{prefix} {key}={value}");
    }
}

pub fn control_event_name(event: i32) -> String {
    match event {
        0 => "ctrl_c".into(),
        1 => "ctrl_break".into(),
        2 => "ctrl_close".into(),
        5 => "ctrl_logoff".into(),
        6 => "ctrl_shutdown".into(),
        other => format!("event_{other}"),
    }
}

/// Deterministically exercise console control-event delivery where safe.
/// `self` is used only for private/new/hidden consoles (or detached control).
/// `skip-shared` avoids signalling the interactive parent's shared console.
pub fn control_self(mode: &str) -> Vec<(String, String)> {
    if mode == "skip-shared" {
        return vec![
            ("control_handler".into(), "skipped-shared".into()),
            ("control_generation".into(), "skipped-shared".into()),
            ("control_event".into(), "skipped-shared".into()),
        ];
    }
    if mode != "self" {
        return vec![("control_event".into(), "none-requested".into())];
    }
    CONTROL_EVENT.store(-1, Ordering::SeqCst);
    unsafe { SetLastError(0) };
    let handler_ok = unsafe { SetConsoleCtrlHandler(Some(control_handler), 1) };
    let handler_err = unsafe { GetLastError() };
    unsafe { SetLastError(0) };
    let generated = unsafe { GenerateConsoleCtrlEvent(1, 0) };
    let generate_err = unsafe { GetLastError() };
    let deadline = Instant::now() + Duration::from_millis(1000);
    while CONTROL_EVENT.load(Ordering::SeqCst) < 0 && Instant::now() < deadline {
        unsafe { Sleep(10) };
    }
    let event = CONTROL_EVENT.load(Ordering::SeqCst);
    unsafe { SetConsoleCtrlHandler(Some(control_handler), 0) };
    vec![
        (
            "control_handler".into(),
            if handler_ok != 0 {
                "ok".into()
            } else {
                format!("err:{handler_err}")
            },
        ),
        (
            "control_generation".into(),
            if generated != 0 {
                "ok".into()
            } else {
                format!("err:{generate_err}")
            },
        ),
        (
            "control_event".into(),
            if event < 0 {
                "none".into()
            } else {
                control_event_name(event)
            },
        ),
    ]
}

pub fn read_stdin_report() -> (usize, bool) {
    let mut bytes = Vec::new();
    let result = std::io::stdin().read_to_end(&mut bytes);
    match result {
        Ok(_) => (bytes.len(), true),
        Err(_) => (bytes.len(), false),
    }
}

pub fn write_bulk(bytes: usize, fill_out: u8, fill_err: u8) {
    if bytes == 0 {
        return;
    }
    let out = vec![fill_out; bytes];
    let err = vec![fill_err; bytes];
    // Both streams exceed a typical pipe buffer; wait_with_output drains
    // both concurrently. The stderr thread uses an independent handle.
    let err_writer = std::thread::spawn(move || {
        let mut stream = std::io::stderr().lock();
        stream.write_all(&err).unwrap();
        stream.flush().unwrap();
    });
    let mut stream = std::io::stdout().lock();
    stream.write_all(&out).unwrap();
    stream.flush().unwrap();
    err_writer.join().unwrap();
}

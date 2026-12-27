//! Process-local interrupt bridge for the one-shot shell-aware ask.
use std::sync::atomic::{AtomicBool, Ordering};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

pub(crate) struct Interrupt {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    previous: libc::sigaction,
}

impl Interrupt {
    pub(crate) fn install() -> Result<Self, &'static str> {
        INTERRUPTED.store(false, Ordering::SeqCst);
        Self::register()
    }

    pub(crate) fn latch(&self) -> &'static AtomicBool {
        &INTERRUPTED
    }
}

/// Clear the latch before each interactive prompt; returns to the prompt
/// after a cancelled turn without immediately cancelling the next one.
pub(crate) fn clear() {
    INTERRUPTED.store(false, Ordering::SeqCst);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Interrupt {
    fn register() -> Result<Self, &'static str> {
        use std::os::fd::AsRawFd;

        extern "C" fn on_interrupt(_: libc::c_int) {
            INTERRUPTED.store(true, Ordering::SeqCst);
        }

        fn verify_input(fd: libc::c_int) -> Result<(), &'static str> {
            let mut mode = unsafe { std::mem::zeroed::<libc::termios>() };
            if unsafe { libc::tcgetattr(fd, &mut mode) } != 0 || mode.c_lflag & libc::ISIG == 0 {
                return Err("terminal interrupt input could not be verified");
            }
            Ok(())
        }

        if unsafe { libc::isatty(libc::STDIN_FILENO) } == 1 {
            verify_input(libc::STDIN_FILENO)?;
        } else {
            // A controlling terminal can still generate SIGINT when every
            // standard stream is redirected. std opens the handle CLOEXEC.
            match std::fs::File::open("/dev/tty") {
                Ok(tty) => verify_input(tty.as_raw_fd())?,
                Err(error) if matches!(error.raw_os_error(), Some(libc::ENXIO | libc::ENODEV)) => {}
                Err(_) => return Err("terminal interrupt input could not be verified"),
            }
        }
        let mut mask = unsafe { std::mem::zeroed::<libc::sigset_t>() };
        if unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut mask) } != 0
            || unsafe { libc::sigismember(&mask, libc::SIGINT) } != 0
        {
            return Err("SIGINT is unavailable on the driving thread");
        }
        let mut action = unsafe { std::mem::zeroed::<libc::sigaction>() };
        let mut previous = unsafe { std::mem::zeroed::<libc::sigaction>() };
        action.sa_sigaction = on_interrupt as *const () as usize;
        action.sa_flags = 0;
        if unsafe {
            libc::sigemptyset(&mut action.sa_mask) != 0
                || libc::sigaction(libc::SIGINT, &action, &mut previous) != 0
        } {
            return Err("the SIGINT handler could not be installed");
        }
        Ok(Self { previous })
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for Interrupt {
    fn drop(&mut self) {
        unsafe { libc::sigaction(libc::SIGINT, &self.previous, std::ptr::null_mut()) };
    }
}

#[cfg(windows)]
unsafe extern "system" fn on_console_event(event: u32) -> i32 {
    use windows_sys::Win32::System::Console::CTRL_C_EVENT;
    if event != CTRL_C_EVENT {
        return 0;
    }
    INTERRUPTED.store(true, Ordering::SeqCst);
    1
}

#[cfg(windows)]
impl Interrupt {
    fn register() -> Result<Self, &'static str> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_INVALID_HANDLE};
        use windows_sys::Win32::System::Console::{
            GetConsoleCP, GetConsoleMode, SetConsoleCtrlHandler, ENABLE_PROCESSED_INPUT,
        };

        // CONIN$ addresses the attached console even with redirected stdin.
        if unsafe { GetConsoleCP() } != 0 {
            let input = std::fs::File::open("CONIN$")
                .map_err(|_| "console interrupt input could not be verified")?;
            let mut mode = 0;
            if unsafe { GetConsoleMode(input.as_raw_handle(), &mut mode) } == 0
                || mode & ENABLE_PROCESSED_INPUT == 0
            {
                return Err("console interrupt input could not be verified");
            }
        } else if unsafe { GetLastError() } != ERROR_INVALID_HANDLE {
            return Err("console interrupt input could not be verified");
        }
        if unsafe { SetConsoleCtrlHandler(Some(on_console_event), 1) } == 0 {
            return Err("the console Ctrl+C handler could not be installed");
        }
        Ok(Self {})
    }
}

#[cfg(windows)]
impl Drop for Interrupt {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
        unsafe { SetConsoleCtrlHandler(Some(on_console_event), 0) };
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
impl Interrupt {
    fn register() -> Result<Self, &'static str> {
        Err("this platform has no embedded interrupt handler")
    }
}

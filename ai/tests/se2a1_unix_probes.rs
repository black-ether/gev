#![cfg(unix)]

//! Platform probes for the Unix supervision mechanisms (SE2a.1).
//! These run on Linux locally and on macOS in CI; results are
//! platform-specific evidence, not inferred across platforms.

use std::mem;
use std::sync::Mutex;
use std::time::{Duration, Instant};

// Manual fork() children inherit every descriptor open in the test
// process. Keep probes serialized so a child from another probe cannot
// keep a pipe write end alive while this probe checks POLLHUP or reaps
// its own child.
static PROBE_SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    PROBE_SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

struct ChildGuard {
    pid: Option<libc::pid_t>,
}

impl ChildGuard {
    fn new(pid: libc::pid_t) -> Self {
        Self { pid: Some(pid) }
    }

    fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
                loop {
                    let mut status = 0;
                    let r = libc::waitpid(pid, &mut status, 0);
                    if r == pid {
                        break;
                    }
                    if r < 0 {
                        let errno = errno_value();
                        if errno == libc::EINTR {
                            continue;
                        }
                        if errno == libc::ECHILD {
                            break;
                        }
                    }
                    break;
                }
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
unsafe fn errno_value() -> i32 {
    *libc::__errno_location()
}

#[cfg(target_os = "macos")]
unsafe fn errno_value() -> i32 {
    *libc::__error()
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
unsafe fn errno_value() -> i32 {
    0
}

fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn reap(pid: libc::pid_t) -> i32 {
    loop {
        let mut status = 0;
        let result = unsafe { libc::waitpid(pid, &mut status, 0) };
        if result == pid {
            return status;
        }
        if result < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        panic!("waitpid({pid}) failed: {}", std::io::Error::last_os_error());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExitObservation {
    NoEvent,
    NonTerminal { code: i32, status: i32 },
    Terminal { code: i32, status: i32 },
}

fn observe_wexited_nowait(pid: libc::pid_t, context: &str) -> ExitObservation {
    let mut info: libc::siginfo_t = unsafe { mem::zeroed() };
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        )
    };
    assert_eq!(r, 0, "{context}: waitid failed");
    let reported = unsafe { info.si_pid() };
    if reported == 0 {
        return ExitObservation::NoEvent;
    }
    assert_eq!(reported, pid, "{context}: unexpected pid");
    let code = info.si_code;
    let status = unsafe { info.si_status() };
    // Darwin can surface a pending stop through waitid even when only
    // WEXITED was requested. Stop/continue are intermediate, non-terminal
    // observations and must not be mistaken for an exit.
    if code == libc::CLD_STOPPED || code == libc::CLD_CONTINUED {
        ExitObservation::NonTerminal { code, status }
    } else {
        ExitObservation::Terminal { code, status }
    }
}

fn wait_exit_nowait(pid: libc::pid_t) -> (i32, i32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match observe_wexited_nowait(pid, "wait_exit_nowait") {
            ExitObservation::Terminal { code, status } => return (code, status),
            ExitObservation::NoEvent | ExitObservation::NonTerminal { .. } => {}
        }
        assert!(Instant::now() < deadline, "leader {pid} never exited");
        sleep_ms(5);
    }
}

fn wait_stop_nowait(pid: libc::pid_t) -> (i32, i32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut info: libc::siginfo_t = unsafe { mem::zeroed() };
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WSTOPPED | libc::WNOWAIT | libc::WNOHANG,
            )
        };
        if r == 0 {
            let reported = unsafe { info.si_pid() };
            if reported == pid {
                return (info.si_code, unsafe { info.si_status() });
            }
        } else {
            panic!(
                "waitid(WSTOPPED) failed: {}",
                std::io::Error::last_os_error()
            );
        }
        assert!(Instant::now() < deadline, "child {pid} never stopped");
        sleep_ms(5);
    }
}

fn wait_pid_gone(pid: libc::pid_t, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let rc = unsafe { libc::kill(pid, 0) };
        if rc < 0 && unsafe { errno_value() } == libc::ESRCH {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep_ms(5);
    }
}

#[test]
fn probe_setsid_creates_session_and_rejects_group_leader() {
    let _serial = serial();
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0);
    if pid == 0 {
        unsafe {
            if libc::setsid() < 0 {
                libc::_exit(100);
            }
            let me = libc::getpid();
            let ok = libc::getsid(0) == me && libc::getpgrp() == me;
            libc::_exit(if ok { 0 } else { 101 });
        }
    }
    let status = reap(pid);
    assert!(libc::WIFEXITED(status));
    assert_eq!(libc::WEXITSTATUS(status), 0, "setsid identity");

    let pid = unsafe { libc::fork() };
    assert!(pid >= 0);
    if pid == 0 {
        unsafe {
            if libc::setpgid(0, 0) != 0 {
                libc::_exit(110);
            }
            let result = libc::setsid();
            let errno = errno_value();
            libc::_exit(if result == -1 && errno == libc::EPERM {
                0
            } else {
                102
            });
        }
    }
    let status = reap(pid);
    assert!(libc::WIFEXITED(status));
    assert_eq!(
        libc::WEXITSTATUS(status),
        0,
        "group leader setsid must fail EPERM"
    );
}

#[test]
fn probe_waitid_wnowait_observes_exit_without_reaping() {
    let _serial = serial();
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0);
    if pid == 0 {
        unsafe { libc::_exit(7) };
    }
    let (code, status) = wait_exit_nowait(pid);
    assert_eq!(code, libc::CLD_EXITED);
    assert_eq!(status, 7);
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "zombie still exists");

    let mut info: libc::siginfo_t = unsafe { mem::zeroed() };
    let repeated = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        )
    };
    assert_eq!(repeated, 0);
    assert_eq!(unsafe { info.si_pid() }, pid);

    let status = reap(pid);
    assert!(libc::WIFEXITED(status));
    assert_eq!(libc::WEXITSTATUS(status), 7);

    let mut after: libc::siginfo_t = unsafe { mem::zeroed() };
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut after,
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        )
    };
    assert_eq!(r, -1);
    assert_eq!(unsafe { errno_value() }, libc::ECHILD);

    let pid = unsafe { libc::fork() };
    assert!(pid >= 0);
    if pid == 0 {
        unsafe {
            libc::kill(libc::getpid(), libc::SIGKILL);
            libc::_exit(0);
        }
    }
    let (code, status) = wait_exit_nowait(pid);
    assert_eq!(code, libc::CLD_KILLED);
    assert_eq!(status, libc::SIGKILL);
    let status = reap(pid);
    assert!(libc::WIFSIGNALED(status));
    assert_eq!(libc::WTERMSIG(status), libc::SIGKILL);
}

#[test]
fn probe_group_signaling_while_leader_unreaped() {
    let _serial = serial();
    let mut pipe_fds = [0 as libc::c_int; 2];
    assert_eq!(unsafe { libc::pipe(pipe_fds.as_mut_ptr()) }, 0);
    let leader = unsafe { libc::fork() };
    assert!(leader >= 0);
    if leader == 0 {
        unsafe {
            libc::close(pipe_fds[0]);
            if libc::setsid() < 0 {
                libc::_exit(120);
            }
            let descendant = libc::fork();
            if descendant == 0 {
                libc::close(pipe_fds[1]);
                loop {
                    libc::pause();
                }
            }
            let bytes = std::slice::from_raw_parts(
                &descendant as *const libc::pid_t as *const u8,
                mem::size_of::<libc::pid_t>(),
            );
            let _ = libc::write(
                pipe_fds[1],
                bytes.as_ptr() as *const libc::c_void,
                bytes.len(),
            );
            libc::close(pipe_fds[1]);
            libc::_exit(0);
        }
    }
    unsafe { libc::close(pipe_fds[1]) };
    let mut descendant_bytes = [0u8; mem::size_of::<libc::pid_t>()];
    let mut got = 0usize;
    while got < descendant_bytes.len() {
        let n = unsafe {
            libc::read(
                pipe_fds[0],
                descendant_bytes[got..].as_mut_ptr() as *mut libc::c_void,
                descendant_bytes.len() - got,
            )
        };
        assert!(n > 0, "failed to read descendant pid");
        got += n as usize;
    }
    unsafe { libc::close(pipe_fds[0]) };
    let descendant = libc::pid_t::from_ne_bytes(descendant_bytes);

    let (code, status) = wait_exit_nowait(leader);
    let group_zero = unsafe { libc::kill(-leader, 0) };
    let group_errno = unsafe { errno_value() };
    let term_result = unsafe { libc::kill(-leader, libc::SIGTERM) };
    let term_errno = unsafe { errno_value() };
    let gone = wait_pid_gone(descendant, Duration::from_secs(2));
    if !gone {
        unsafe {
            libc::kill(-leader, libc::SIGKILL);
            libc::kill(descendant, libc::SIGKILL);
        }
    }
    let leader_status = reap(leader);
    let after_reap = unsafe { libc::kill(-leader, 0) };
    let after_reap_errno = unsafe { errno_value() };

    assert_eq!(code, libc::CLD_EXITED);
    assert_eq!(status, 0);
    assert_eq!(group_zero, 0, "errno {group_errno}");
    assert_eq!(term_result, 0, "errno {term_errno}");
    assert!(gone, "group TERM did not terminate descendant {descendant}");
    assert!(libc::WIFEXITED(leader_status));
    assert_eq!(libc::WEXITSTATUS(leader_status), 0);
    assert_eq!(after_reap, -1);
    assert_eq!(after_reap_errno, libc::ESRCH);

    let zombie = unsafe { libc::fork() };
    assert!(zombie >= 0);
    if zombie == 0 {
        unsafe {
            if libc::setsid() < 0 {
                libc::_exit(121);
            }
            libc::_exit(0);
        }
    }
    let (code, status) = wait_exit_nowait(zombie);
    assert_eq!(code, libc::CLD_EXITED);
    assert_eq!(status, 0);
    let zombie_group_zero = unsafe { libc::kill(-zombie, 0) };
    let zombie_group_errno = unsafe { errno_value() };
    let zombie_term = unsafe { libc::kill(-zombie, libc::SIGTERM) };
    let zombie_term_errno = unsafe { errno_value() };
    let zombie_status = reap(zombie);
    let zombie_after_reap = unsafe { libc::kill(-zombie, 0) };
    let zombie_after_errno = unsafe { errno_value() };
    assert!(libc::WIFEXITED(zombie_status));
    #[cfg(target_os = "linux")]
    {
        assert_eq!(
            zombie_group_zero, 0,
            "zombie-only group kill 0 errno {zombie_group_errno}"
        );
        assert_eq!(
            zombie_term, 0,
            "zombie-only group TERM errno {zombie_term_errno}"
        );
    }
    #[cfg(target_os = "macos")]
    {
        // Darwin reports EPERM for a group whose only member is the
        // unreaped zombie leader (observed in CI run 50127292600).
        assert!(
            zombie_group_zero == 0
                || (zombie_group_zero == -1 && zombie_group_errno == libc::EPERM),
            "unexpected Darwin zombie-only kill(-pgid,0): rc={zombie_group_zero} errno={zombie_group_errno}"
        );
        assert_eq!(zombie_term, -1);
        assert_eq!(zombie_term_errno, libc::EPERM);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (
            zombie_group_zero,
            zombie_group_errno,
            zombie_term,
            zombie_term_errno,
        );
    }
    assert_eq!(zombie_after_reap, -1);
    assert_eq!(zombie_after_errno, libc::ESRCH);
}

extern "C" fn on_alarm(_signal: libc::c_int) {}

#[test]
fn probe_nonblocking_pipe_and_bounded_poll() {
    let _serial = serial();
    let mut p = [0 as libc::c_int; 2];
    assert_eq!(unsafe { libc::pipe(p.as_mut_ptr()) }, 0);
    let flags = unsafe { libc::fcntl(p[0], libc::F_GETFL) };
    assert!(flags >= 0);
    assert!(unsafe { libc::fcntl(p[0], libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0);

    let mut pfd = libc::pollfd {
        fd: p[0],
        events: libc::POLLIN,
        revents: 0,
    };
    let started = Instant::now();
    let r = unsafe { libc::poll(&mut pfd, 1, 50) };
    let elapsed = started.elapsed();
    assert_eq!(r, 0);
    assert_eq!(pfd.revents, 0);
    assert!(elapsed >= Duration::from_millis(30), "elapsed {elapsed:?}");
    assert!(elapsed < Duration::from_secs(2));

    let mut buf = [0u8; 4096];
    let r = unsafe { libc::read(p[0], buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
    assert_eq!(r, -1);
    let errno = unsafe { errno_value() };
    assert!(errno == libc::EAGAIN || errno == libc::EWOULDBLOCK);

    let wflags = unsafe { libc::fcntl(p[1], libc::F_GETFL) };
    assert!(wflags >= 0);
    assert!(unsafe { libc::fcntl(p[1], libc::F_SETFL, wflags | libc::O_NONBLOCK) } >= 0);
    let mut capacity = 0usize;
    loop {
        let w = unsafe { libc::write(p[1], buf.as_ptr() as *const libc::c_void, buf.len()) };
        if w > 0 {
            capacity += w as usize;
        } else {
            let errno = unsafe { errno_value() };
            assert!(errno == libc::EAGAIN || errno == libc::EWOULDBLOCK);
            break;
        }
    }
    assert!(capacity > 0);

    pfd.revents = 0;
    let r = unsafe { libc::poll(&mut pfd, 1, 50) };
    assert_eq!(r, 1);
    assert_ne!(pfd.revents & libc::POLLIN, 0);

    let mut drained = 0usize;
    loop {
        let n = unsafe { libc::read(p[0], buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n > 0 {
            drained += n as usize;
        } else {
            break;
        }
    }
    assert_eq!(drained, capacity);

    // A process-directed signal may be delivered to any test-harness
    // thread, so exercise the interrupting alarm in a single-threaded
    // forked child.
    let started = Instant::now();
    let signal_child = unsafe { libc::fork() };
    assert!(signal_child >= 0);
    if signal_child == 0 {
        unsafe {
            let mut action: libc::sigaction = mem::zeroed();
            action.sa_sigaction = on_alarm as *const () as libc::sighandler_t;
            action.sa_flags = 0;
            if libc::sigaction(libc::SIGALRM, &action, std::ptr::null_mut()) != 0 {
                libc::_exit(2);
            }
            let mut itv: libc::itimerval = mem::zeroed();
            itv.it_value.tv_sec = 0;
            itv.it_value.tv_usec = 50_000;
            if libc::setitimer(libc::ITIMER_REAL, &itv, std::ptr::null_mut()) != 0 {
                libc::_exit(3);
            }
            let mut child_pfd = libc::pollfd {
                fd: p[0],
                events: libc::POLLIN,
                revents: 0,
            };
            let r = libc::poll(&mut child_pfd, 1, 1000);
            let errno = errno_value();
            libc::_exit(if r == -1 && errno == libc::EINTR {
                0
            } else {
                1
            });
        }
    }
    let status = reap(signal_child);
    let elapsed = started.elapsed();
    assert!(libc::WIFEXITED(status));
    assert_eq!(libc::WEXITSTATUS(status), 0, "poll was not interrupted");
    assert!(elapsed >= Duration::from_millis(20), "elapsed {elapsed:?}");
    assert!(elapsed < Duration::from_secs(1));
    pfd.revents = 0;

    unsafe { libc::close(p[1]) };
    pfd.revents = 0;
    let r = unsafe { libc::poll(&mut pfd, 1, 50) };
    assert_eq!(r, 1);
    assert_ne!(pfd.revents & libc::POLLHUP, 0);
    let n = unsafe { libc::read(p[0], buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
    assert_eq!(n, 0);
    unsafe { libc::close(p[0]) };
}

#[test]
fn probe_stopped_process_and_errno_behavior() {
    let _serial = serial();
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0);
    if pid == 0 {
        unsafe {
            if libc::setsid() < 0 {
                libc::_exit(130);
            }
            libc::raise(libc::SIGSTOP);
            libc::_exit(0);
        }
    }
    let mut guard = ChildGuard::new(pid);
    let (code, status) = wait_stop_nowait(pid);
    assert_eq!(code, libc::CLD_STOPPED);
    assert_eq!(status, libc::SIGSTOP);

    let stopped_observation = observe_wexited_nowait(pid, "stopped child");
    match stopped_observation {
        ExitObservation::NoEvent => {}
        ExitObservation::NonTerminal { code, status } => {
            assert_eq!(code, libc::CLD_STOPPED);
            assert_eq!(status, libc::SIGSTOP);
        }
        ExitObservation::Terminal { code, status } => {
            panic!("stopped child reported a terminal waitid event code={code} status={status}")
        }
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    assert_eq!(
        stopped_observation,
        ExitObservation::NoEvent,
        "Linux WEXITED-only waitid must not report a stopped process"
    );

    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    sleep_ms(100);
    let after_term = observe_wexited_nowait(pid, "TERM while stopped");
    let terminated_before_continue = match after_term {
        ExitObservation::Terminal { code, status } => {
            assert_eq!(
                code,
                libc::CLD_KILLED,
                "TERM on stopped child must terminate by signal"
            );
            assert_eq!(status, libc::SIGTERM);
            true
        }
        ExitObservation::NonTerminal { code, status } => {
            assert_eq!(code, libc::CLD_STOPPED);
            assert_eq!(status, libc::SIGSTOP);
            false
        }
        ExitObservation::NoEvent => false,
    };
    #[cfg(any(target_os = "linux", target_os = "android"))]
    assert!(
        !terminated_before_continue,
        "Linux must keep TERM pending while the child is stopped"
    );
    if !terminated_before_continue {
        assert_eq!(unsafe { libc::kill(pid, libc::SIGCONT) }, 0);
        let (code, status) = wait_exit_nowait(pid);
        assert_eq!(code, libc::CLD_KILLED);
        assert_eq!(status, libc::SIGTERM);
    }
    let status = reap(pid);
    guard.disarm();
    assert!(libc::WIFSIGNALED(status));
    assert_eq!(libc::WTERMSIG(status), libc::SIGTERM);

    let gone_pid = pid;
    assert_eq!(unsafe { libc::kill(gone_pid, 0) }, -1);
    assert_eq!(unsafe { errno_value() }, libc::ESRCH);
    assert_eq!(unsafe { libc::kill(-gone_pid, 0) }, -1);
    assert_eq!(unsafe { errno_value() }, libc::ESRCH);

    let pid = unsafe { libc::fork() };
    assert!(pid >= 0);
    if pid == 0 {
        unsafe {
            if libc::setsid() < 0 {
                libc::_exit(131);
            }
            libc::raise(libc::SIGSTOP);
            libc::_exit(0);
        }
    }
    let mut guard = ChildGuard::new(pid);
    let (code, status) = wait_stop_nowait(pid);
    assert_eq!(code, libc::CLD_STOPPED);
    assert_eq!(status, libc::SIGSTOP);
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    let (code, status) = wait_exit_nowait(pid);
    assert_eq!(code, libc::CLD_KILLED);
    assert_eq!(status, libc::SIGKILL);
    let status = reap(pid);
    guard.disarm();
    assert!(libc::WIFSIGNALED(status));
    assert_eq!(libc::WTERMSIG(status), libc::SIGKILL);
}

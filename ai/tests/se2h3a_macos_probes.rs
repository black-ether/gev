//! SE2-H3a-M — native macOS descriptor-closure feasibility probes.
//!
//! Research fixtures only; no production code is exercised or
//! changed. Every test is `#[ignore]`d so the file never runs in
//! the normal suite: the dedicated `h3a-macos-probes` workflow runs
//! it with `--ignored --test-threads=1 --nocapture` on macOS
//! runners and archives the output as a research artifact.
//!
//! Case mapping (H3a-R1 -> this assignment): m1 = M1 (primitive
//! availability), m2 = M2' (closure bound), m3 = M2'(3)/M4/M5
//! (CLOEXEC marking sweep: correctness, cost, handshake), m4 = M3
//! (reverse-inheritance race + scratch launch gate + EOF harm).
//! The posix_spawn CLOEXEC_DEFAULT check (M6, optional) is folded
//! into m1.
#![cfg(target_os = "macos")]

use std::ffi::{CStr, CString};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use libc::{c_char, c_int, c_void};

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

fn errno() -> c_int {
    unsafe { *libc::__error() }
}

fn fd_is_open(fd: c_int) -> bool {
    let rc = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    rc != -1
}

fn fd_flags(fd: c_int) -> c_int {
    unsafe { libc::fcntl(fd, libc::F_GETFD) }
}

fn fd_is_pipe(fd: c_int) -> bool {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::fstat(fd, &mut st) };
    if rc != 0 {
        return false;
    }
    (st.st_mode & libc::S_IFMT) == libc::S_IFIFO
}

fn set_cloexec(fd: c_int) -> bool {
    let flags = fd_flags(fd);
    if flags < 0 {
        return false;
    }
    let rc = unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    rc == 0
}

/// Plain pipe() with NO CLOEXEC — the macOS creation pattern.
fn plain_pipe() -> (c_int, c_int) {
    let mut fds: [c_int; 2] = [0; 2];
    let rc = unsafe { libc::pipe(fds.as_mut_ptr()) };
    assert_eq!(rc, 0, "pipe() failed: errno {}", errno());
    (fds[0], fds[1])
}

fn sysctl_i64(name: &str) -> Option<i64> {
    let cname = CString::new(name).ok()?;
    let mut val: i64 = 0;
    let mut len = std::mem::size_of::<i64>();
    let rc = unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            &mut val as *mut i64 as *mut c_void,
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc == 0 {
        Some(val)
    } else {
        None
    }
}

fn nofile_limits() -> (u64, u64) {
    let mut rl: libc::rlimit = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut rl) };
    assert_eq!(rc, 0, "getrlimit failed: errno {}", errno());
    (rl.rlim_cur as u64, rl.rlim_max as u64)
}

/// Parent-side self enumeration through proc_pidinfo(PROC_PIDLISTFDS).
/// Returns (fds, raw byte count of the sizing call) so the probe can
/// report buffer behaviour, or None on failure.
fn enumerate_fds() -> Option<(Vec<c_int>, c_int)> {
    unsafe {
        let sizing = libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDLISTFDS,
            0,
            std::ptr::null_mut(),
            0,
        );
        if sizing <= 0 {
            return None;
        }
        let entry = std::mem::size_of::<libc::proc_fdinfo>() as c_int;
        // Slack for descriptors opened between the two calls.
        let cap = (sizing / entry) as usize + 64;
        let mut buf: Vec<libc::proc_fdinfo> = Vec::with_capacity(cap);
        let got = libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDLISTFDS,
            0,
            buf.as_mut_ptr() as *mut c_void,
            (cap as c_int) * entry,
        );
        if got <= 0 {
            return None;
        }
        let n = (got / entry) as usize;
        buf.set_len(n);
        Some((buf.iter().map(|f| f.proc_fd).collect(), sizing))
    }
}

/// The proposed combined closure bound (exclusive): the sweep marks
/// [3, bound). Components are printed by callers so the bound's
/// derivation is auditable, never assumed.
fn combined_bound() -> (i64, Vec<String>) {
    let mut parts: Vec<String> = Vec::new();
    let mut b: i64 = 0;
    if let Some(v) = sysctl_i64("kern.maxfilesperproc") {
        parts.push(format!("kern.maxfilesperproc={v}"));
        b = b.max(v);
    }
    let (soft, hard) = nofile_limits();
    parts.push(format!("rlimit_soft={soft}"));
    if hard != libc::RLIM_INFINITY as u64 {
        parts.push(format!("rlimit_hard={hard}"));
        b = b.max(hard as i64);
    } else {
        parts.push("rlimit_hard=INF".to_string());
    }
    if let Some((fds, _)) = enumerate_fds() {
        if let Some(&hi) = fds.iter().max() {
            parts.push(format!("highest_enumerated={hi}"));
            b = b.max(hi as i64 + 1);
        }
    }
    (b, parts)
}

/// The proposed H3b macOS closure: a CLOEXEC *marking* sweep over
/// [3, bound) in the fork child, preserving one descriptor (the
/// exec-error handshake writer, itself already CLOEXEC).
/// EBADF is expected (sparse table) and skipped; EINTR retries;
/// any other error fails closed.
unsafe fn sweep_mark_cloexec(bound: c_int, preserve: c_int) -> Result<(), c_int> {
    let mut fd: c_int = 3;
    while fd < bound {
        if fd != preserve {
            loop {
                let rc = unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
                if rc == 0 {
                    break;
                }
                let e = errno();
                if e == libc::EBADF {
                    break;
                }
                if e == libc::EINTR {
                    continue;
                }
                return Err(e);
            }
        }
        fd += 1;
    }
    Ok(())
}

/// Deliberately broken sweep variant (invalid fcntl command) used to
/// prove the setup-failure handshake path reports instead of exec'ing.
unsafe fn sweep_broken(bound: c_int, preserve: c_int) -> Result<(), c_int> {
    let mut fd: c_int = 3;
    while fd < bound {
        if fd != preserve {
            let rc = unsafe { libc::fcntl(fd, 9999, libc::FD_CLOEXEC) };
            if rc != 0 {
                return Err(errno());
            }
        }
        fd += 1;
    }
    Ok(())
}

fn dlsym_present(name: &str) -> bool {
    let cname = CString::new(name).unwrap();
    let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, cname.as_ptr()) };
    !p.is_null()
}

// ---------------------------------------------------------------------------
// M1 — platform primitives
// ---------------------------------------------------------------------------

#[test]
#[ignore]
fn m1_platform_primitives() {
    // Environment identity.
    let mut uts: libc::utsname = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::uname(&mut uts) }, 0);
    let sysname = unsafe { CStr::from_ptr(uts.sysname.as_ptr()) }.to_string_lossy();
    let release = unsafe { CStr::from_ptr(uts.release.as_ptr()) }.to_string_lossy();
    let machine = unsafe { CStr::from_ptr(uts.machine.as_ptr()) }.to_string_lossy();
    println!("M1 uname: {sysname} {release} {machine}");
    println!("M1 rust arch: {}", std::env::consts::ARCH);
    if let Ok(out) = Command::new("/usr/bin/sw_vers").output() {
        println!("M1 sw_vers: {}", String::from_utf8_lossy(&out.stdout).replace('\n', "; "));
    }

    // Primitive absence / presence in libSystem (native evidence).
    for sym in ["close_range", "closefrom", "pipe2"] {
        println!("M1 dlsym {sym}: {}", if dlsym_present(sym) { "PRESENT" } else { "ABSENT" });
    }
    println!("M1 dlsym posix_spawn (sanity): {}", if dlsym_present("posix_spawn") { "PRESENT" } else { "ABSENT" });

    // Limits and sysctls.
    let (soft, hard) = nofile_limits();
    println!("M1 RLIMIT_NOFILE soft={soft} hard={}", if hard == libc::RLIM_INFINITY as u64 { "INF".into() } else { hard.to_string() });
    println!("M1 sysconf(_SC_OPEN_MAX)={}", unsafe { libc::sysconf(libc::_SC_OPEN_MAX) });
    println!("M1 kern.maxfilesperproc={:?}", sysctl_i64("kern.maxfilesperproc"));
    println!("M1 kern.maxfiles={:?}", sysctl_i64("kern.maxfiles"));

    // pipe + fcntl CLOEXEC round trip (the only creation pattern).
    let (r, w) = plain_pipe();
    assert!(fd_is_open(r) && fd_is_open(w));
    assert_eq!(fd_flags(w) & libc::FD_CLOEXEC, 0, "plain pipe must start non-CLOEXEC");
    assert!(set_cloexec(w));
    assert_ne!(fd_flags(w) & libc::FD_CLOEXEC, 0);
    println!("M1 pipe()+fcntl(F_SETFD, FD_CLOEXEC) round trip: OK");

    // proc_pidinfo self-enumeration sees a known sentinel.
    match enumerate_fds() {
        Some((fds, sizing)) => {
            println!("M1 proc_pidinfo: sizing_bytes={sizing} enumerated={} contains_pipe_read={}", fds.len(), fds.contains(&r));
            assert!(fds.contains(&r), "enumeration must contain the sentinel pipe read end");
        }
        None => panic!("proc_pidinfo self-enumeration failed: errno {}", errno()),
    }
    unsafe {
        libc::close(r);
        libc::close(w);
    }

    // M6 (folded in): POSIX_SPAWN_CLOEXEC_DEFAULT via posix_spawn.
    // A non-CLOEXEC pipe read end is the target; a re-exec'd helper
    // fstats it in its own image. Control spawn (no flag) must see
    // it; flagged spawn must not.
    let (tr, tw) = plain_pipe();
    let exe = std::env::current_exe().unwrap();
    let exe_c = CString::new(exe.to_string_lossy().as_bytes()).unwrap();
    let arg0 = exe_c.clone();
    let arg1 = CString::new("--exact").unwrap();
    let arg2 = CString::new("m4_checkfd_helper").unwrap();
    let arg3 = CString::new("--nocapture").unwrap();
    let arg4 = CString::new("--ignored").unwrap();
    let env_target = CString::new(format!("GEV_H3AM_TARGET_FD={tr}")).unwrap();
    let env_path = CString::new("PATH=/usr/bin:/bin").unwrap();
    for (label, cloexec_default) in [("control-no-flag", false), ("CLOEXEC_DEFAULT", true)] {
        let mut argv: [*mut c_char; 6] = [
            arg0.as_ptr() as *mut c_char,
            arg1.as_ptr() as *mut c_char,
            arg2.as_ptr() as *mut c_char,
            arg3.as_ptr() as *mut c_char,
            arg4.as_ptr() as *mut c_char,
            std::ptr::null_mut(),
        ];
        let mut envp: [*mut c_char; 3] = [
            env_target.as_ptr() as *mut c_char,
            env_path.as_ptr() as *mut c_char,
            std::ptr::null_mut(),
        ];
        let mut pid: libc::pid_t = 0;
        let rc = unsafe {
            if cloexec_default {
                let mut attr: libc::posix_spawnattr_t = std::mem::zeroed();
                assert_eq!(libc::posix_spawnattr_init(&mut attr), 0);
                assert_eq!(
                    libc::posix_spawnattr_setflags(&mut attr, libc::POSIX_SPAWN_CLOEXEC_DEFAULT as i16),
                    0
                );
                let rc = libc::posix_spawn(
                    &mut pid,
                    exe_c.as_ptr(),
                    std::ptr::null(),
                    &attr,
                    argv.as_mut_ptr(),
                    envp.as_mut_ptr(),
                );
                libc::posix_spawnattr_destroy(&mut attr);
                rc
            } else {
                libc::posix_spawn(
                    &mut pid,
                    exe_c.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    argv.as_mut_ptr(),
                    envp.as_mut_ptr(),
                )
            }
        };
        assert_eq!(rc, 0, "posix_spawn({label}) failed rc={rc}");
        let mut status: c_int = 0;
        assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
        let code = if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else { -1 };
        println!("M1/M6 posix_spawn {label}: helper_exit={code} (42 = target inherited)");
        if cloexec_default {
            assert_eq!(code, 0, "CLOEXEC_DEFAULT must strip the non-CLOEXEC target");
        } else {
            assert_eq!(code, 42, "control spawn must inherit the non-CLOEXEC target");
        }
    }
    unsafe {
        libc::close(tr);
        libc::close(tw);
    }
    println!("M1 DONE");
}

// ---------------------------------------------------------------------------
// Fixture subprocess modes (re-exec'd; limit changes live here only)
// ---------------------------------------------------------------------------

const MODE_ENV: &str = "GEV_H3AM_MODE";
const TARGET_ENV: &str = "GEV_H3AM_TARGET_FD";

fn run_fixture_mode(mode: &str) -> ! {
    match mode {
        "soft" | "hard" => fixture_limit(mode),
        "dense" => fixture_dense(),
        "sweep" => fixture_sweep(),
        other => {
            println!("FIXTURE unknown mode {other}");
            std::process::exit(2);
        }
    }
}

#[test]
#[ignore]
fn h3am_fixture_modes() {
    if let Ok(mode) = std::env::var(MODE_ENV) {
        run_fixture_mode(&mode);
    }
    // Not a fixture invocation: nothing to do.
}

fn spawn_fixture(mode: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    let out = Command::new(exe)
        .args(["--exact", "h3am_fixture_modes", "--nocapture", "--ignored"])
        .env(MODE_ENV, mode)
        .output()
        .expect("fixture spawn failed");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    println!("--- fixture mode={mode} status={:?} ---\n{text}", out.status.code());
    assert!(out.status.success(), "fixture mode {mode} failed");
    text
}

/// M2 fixture: sentinel at fd 300, then lower soft (mode=soft) or
/// soft+hard (mode=hard); report survival, enumeration completeness
/// and combined-bound coverage. The fixture asserts *consistency*
/// (if the sentinel survives, enumeration must see it and the bound
/// must cover it), not a predetermined Darwin behaviour.
fn fixture_limit(mode: &str) -> ! {
    unsafe {
        // Room for fd 300: raise the soft limit up to the hard one.
        let (soft, hard) = nofile_limits();
        if soft < 1024 {
            let mut rl: libc::rlimit = std::mem::zeroed();
            rl.rlim_cur = if hard == libc::RLIM_INFINITY as u64 { 8192 } else { hard.min(8192) } as _;
            rl.rlim_max = hard as _;
            assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &rl), 0, "raise soft failed");
        }
        let path = CString::new("/dev/null").unwrap();
        let fd = libc::open(path.as_ptr(), libc::O_RDONLY);
        assert!(fd >= 0);
        assert_eq!(libc::dup2(fd, 300), 300);
        libc::close(fd);
        assert!(fd_is_open(300), "sentinel must be open before lowering");

        let mut rl: libc::rlimit = std::mem::zeroed();
        assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut rl), 0);
        if mode == "soft" {
            rl.rlim_cur = 64;
        } else {
            rl.rlim_cur = 64;
            rl.rlim_max = 64;
        }
        let rc = libc::setrlimit(libc::RLIMIT_NOFILE, &rl);
        println!("M2[{mode}] setrlimit(64{}) rc={rc} errno={}", if mode == "hard" { ",64" } else { "" }, errno());

        let survived = fd_is_open(300);
        println!("M2[{mode}] SENTINEL_AFTER_LOWER: {}", if survived { "OPEN" } else { "CLOSED" });
        let (bound, parts) = combined_bound();
        println!("M2[{mode}] bound components: {}", parts.join(" "));
        println!("M2[{mode}] BOUND={bound} COVERS_300={}", bound > 300);
        let consistent = if survived {
            match enumerate_fds() {
                Some((fds, _)) => fds.contains(&300) && bound > 300,
                None => false,
            }
        } else {
            true // nothing survives to cover; bound question is moot
        };
        println!("M2[{mode}] ENUM_SEES_SENTINEL: {}", match enumerate_fds() { Some((fds, _)) => fds.contains(&300), None => false });
        println!("M2[{mode}] VERDICT: {}", if consistent { "CONSISTENT" } else { "INCONSISTENT" });
        std::process::exit(if consistent { 0 } else { 1 });
    }
}

/// M3 dense fixture: ~5,000 open descriptors, sweep cost and
/// flag-preservation checks, all inside this fixture process.
fn fixture_dense() -> ! {
    unsafe {
        let (soft, hard) = nofile_limits();
        let target: u64 = if hard == libc::RLIM_INFINITY as u64 { 16384 } else { hard.min(16384) };
        if soft < target {
            let mut rl: libc::rlimit = std::mem::zeroed();
            rl.rlim_cur = target as _;
            rl.rlim_max = hard as _;
            assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &rl), 0, "raise soft failed");
        }
        let path = CString::new("/dev/null").unwrap();
        let mut fds: Vec<c_int> = Vec::new();
        for _ in 0..5000 {
            let fd = libc::open(path.as_ptr(), libc::O_RDONLY);
            if fd < 0 {
                break;
            }
            fds.push(fd);
        }
        let opened = fds.len();
        let highest = *fds.iter().max().unwrap_or(&0);
        let preserve = fds[opened / 2];
        let preserve_flags_before = fd_flags(preserve);
        let (bound, parts) = combined_bound();
        println!("M3[dense] opened={opened} highest={highest} bound={bound} components: {}", parts.join(" "));
        let t0 = Instant::now();
        let result = sweep_mark_cloexec(bound as c_int, preserve);
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!("M3[dense] sweep result_ok={} cost_ms={ms:.3} syscalls={}", result.is_ok(), bound - 3);
        assert!(result.is_ok(), "dense sweep failed: {:?}", result.err());
        // Preservation / marking checks.
        assert_eq!(fd_flags(0) & libc::FD_CLOEXEC, 0, "stdin must stay unmarked");
        assert_eq!(fd_flags(1) & libc::FD_CLOEXEC, 0, "stdout must stay unmarked");
        assert_eq!(fd_flags(2) & libc::FD_CLOEXEC, 0, "stderr must stay unmarked");
        assert_eq!(fd_flags(preserve), preserve_flags_before, "preserved fd must stay unmarked");
        assert_ne!(fd_flags(highest) & libc::FD_CLOEXEC, 0, "high sentinel must be marked");
        println!("M3[dense] DENSE_OK");
        std::process::exit(0);
    }
}

/// M3 sparse fixture: the full fork-child sweep + exec inventory
/// check and the setup-failure handshake check, mirroring the
/// executor's child ordering (dup2 first, sweep last before exec).
fn fixture_sweep() -> ! {
    unsafe {
        // Sentinels: file at 50, socket at 51 (both non-CLOEXEC).
        let path = CString::new("/dev/null").unwrap();
        let f = libc::open(path.as_ptr(), libc::O_RDONLY);
        assert!(f >= 0);
        assert_eq!(libc::dup2(f, 50), 50);
        libc::close(f);
        let mut sv: [c_int; 2] = [0; 2];
        assert_eq!(libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, sv.as_mut_ptr()), 0);
        assert_eq!(libc::dup2(sv[0], 51), 51);
        libc::close(sv[0]);
        libc::close(sv[1]);

        let (bound, parts) = combined_bound();
        println!("M3[sparse] bound={bound} components: {}", parts.join(" "));

        let listing = run_sweep_child(false, bound as c_int);
        println!("M3[sparse] exec'd image fds: {listing:?}");
        let nums: Vec<i32> = listing.iter().filter_map(|s| s.parse().ok()).collect();
        assert!(nums.contains(&0) && nums.contains(&1) && nums.contains(&2), "stdio must survive: {nums:?}");
        assert!(!nums.contains(&50), "file sentinel must not survive: {nums:?}");
        assert!(!nums.contains(&51), "socket sentinel must not survive: {nums:?}");
        println!("M3[sparse] SPARSE_OK");

        // Setup failure: broken sweep must report stage 8 through
        // the handshake and never exec.
        let (record, listing2) = run_sweep_child_record(true, bound as c_int);
        println!("M3[failure] handshake record: {record:?} listing: {listing2:?}");
        assert_eq!(record.map(|(stage, _)| stage), Some(8), "failure must report STAGE_CLOSE_FDS");
        assert!(listing2.is_empty(), "a failed sweep must never exec");
        println!("M3[failure] FAILURE_OK");
        std::process::exit(0);
    }
}

/// Fork a child that mirrors exec_child ordering with the sweep as
/// the last setup step, exec'ing `/bin/ls /dev/fd`. Returns the
/// exec'd image's fd listing. Panics unless the handshake reports
/// success (EOF with no record).
fn run_sweep_child(broken: bool, bound: c_int) -> Vec<String> {
    let (record, listing) = run_sweep_child_record(broken, bound);
    assert!(record.is_none(), "expected exec success, got handshake record {record:?}");
    listing
}

/// Returns (handshake record if any, fd listing if exec happened).
fn run_sweep_child_record(broken: bool, bound: c_int) -> (Option<(i32, i32)>, Vec<String>) {
    unsafe {
        // Output pipe (child stdout) and handshake pipe. The
        // handshake ends are made CLOEXEC (the macOS two-step);
        // the output write end is consumed by dup2 before the sweep.
        let (out_r, out_w) = plain_pipe();
        let (hs_r, hs_w) = plain_pipe();
        assert!(set_cloexec(hs_r) && set_cloexec(hs_w));
        let devnull = CString::new("/dev/null").unwrap();
        let dn = libc::open(devnull.as_ptr(), libc::O_RDONLY);
        assert!(dn >= 0);

        // Pre-build exec arguments before fork (async-signal safety).
        let prog = CString::new("/bin/ls").unwrap();
        let a0 = CString::new("ls").unwrap();
        let a1 = CString::new("/dev/fd").unwrap();
        let ep = CString::new("PATH=/usr/bin:/bin").unwrap();
        let argv: [*const c_char; 4] = [a0.as_ptr(), a1.as_ptr(), std::ptr::null(), std::ptr::null()];
        let envp: [*const c_char; 2] = [ep.as_ptr(), std::ptr::null()];

        let pid = libc::fork();
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            // Child: only async-signal-safe calls from here.
            libc::close(out_r);
            libc::close(hs_r);
            libc::dup2(dn, 0);
            libc::dup2(out_w, 1);
            libc::dup2(out_w, 2);
            if dn > 2 {
                libc::close(dn);
            }
            if out_w > 2 {
                libc::close(out_w);
            }
            let sweep = if broken {
                sweep_broken(bound, hs_w)
            } else {
                sweep_mark_cloexec(bound, hs_w)
            };
            if let Err(e) = sweep {
                let rec: [i32; 2] = [8, e];
                libc::write(hs_w, rec.as_ptr() as *const c_void, 8);
                libc::_exit(127);
            }
            libc::execve(prog.as_ptr(), argv.as_ptr(), envp.as_ptr());
            let rec: [i32; 2] = [6, errno()];
            libc::write(hs_w, rec.as_ptr() as *const c_void, 8);
            libc::_exit(127);
        }
        // Parent.
        libc::close(out_w);
        libc::close(hs_w);
        libc::close(dn);
        let mut recbuf: [u8; 8] = [0; 8];
        let mut got = 0usize;
        while got < 8 {
            let n = libc::read(hs_r, recbuf[got..].as_mut_ptr() as *mut c_void, 8 - got);
            if n <= 0 {
                break;
            }
            got += n as usize;
        }
        libc::close(hs_r);
        let record = if got == 8 {
            Some((
                i32::from_ne_bytes(recbuf[0..4].try_into().unwrap()),
                i32::from_ne_bytes(recbuf[4..8].try_into().unwrap()),
            ))
        } else {
            None
        };
        let mut out = String::new();
        let mut chunk: [u8; 1024] = [0; 1024];
        loop {
            let n = libc::read(out_r, chunk.as_mut_ptr() as *mut c_void, chunk.len());
            if n <= 0 {
                break;
            }
            out.push_str(&String::from_utf8_lossy(&chunk[..n as usize]));
        }
        libc::close(out_r);
        let mut status: c_int = 0;
        libc::waitpid(pid, &mut status, 0);
        (record, out.split_whitespace().map(|s| s.to_string()).collect())
    }
}

// ---------------------------------------------------------------------------
// M2 — descriptor closure bound (parent side)
// ---------------------------------------------------------------------------

#[test]
#[ignore]
fn m2_descriptor_bound() {
    println!("M2 kern.maxfilesperproc={:?} (read-only; lowering NOT attempted: shared runner, machine-wide, privileged)", sysctl_i64("kern.maxfilesperproc"));
    println!("M2 SYSCTL_LOWERING: OUTSTANDING — requires an isolated disposable environment with explicit authorization");
    for mode in ["soft", "hard"] {
        let text = spawn_fixture(mode);
        assert!(text.contains("VERDICT: CONSISTENT"), "M2[{mode}] bound machinery inconsistent with observed survival:\n{text}");
    }
    // Enumeration failure behaviour: invalid pid must fail, and a
    // too-small buffer must return a truncated-but-valid prefix
    // (documented Darwin behaviour — recorded, not assumed).
    unsafe {
        let bad = libc::proc_pidinfo(-1, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0);
        println!("M2 proc_pidinfo(invalid pid) sizing call: {bad} errno={}", errno());
        assert!(bad <= 0, "invalid pid must not produce a size");
        let mut one: libc::proc_fdinfo = std::mem::zeroed();
        let got = libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDLISTFDS,
            0,
            &mut one as *mut libc::proc_fdinfo as *mut c_void,
            std::mem::size_of::<libc::proc_fdinfo>() as c_int,
        );
        println!("M2 proc_pidinfo(one-entry buffer): returned {got} bytes");
        assert!(got > 0, "small buffer should still return the first entry");
    }
    println!("M2 DONE");
}

// ---------------------------------------------------------------------------
// M3 — sweep correctness and cost (parent side)
// ---------------------------------------------------------------------------

#[test]
#[ignore]
fn m3_sweep_correctness_and_cost() {
    let sparse = spawn_fixture("sweep");
    assert!(sparse.contains("SPARSE_OK"), "sparse sweep scenario failed:\n{sparse}");
    assert!(sparse.contains("FAILURE_OK"), "failure-handshake scenario failed:\n{sparse}");
    let dense = spawn_fixture("dense");
    assert!(dense.contains("DENSE_OK"), "dense sweep scenario failed:\n{dense}");
    println!("M3 EINTR: NOT INJECTED — retry-on-EINTR is by construction in the sweep loop; no signal was delivered mid-sweep in these fixtures");
    println!("M3 DONE");
}

// ---------------------------------------------------------------------------
// M4 — reverse inheritance: race, scratch gate, EOF harm
// ---------------------------------------------------------------------------

#[test]
#[ignore]
fn m4_checkfd_helper() {
    if let Ok(v) = std::env::var(TARGET_ENV) {
        if let Ok(fd) = v.parse::<c_int>() {
            std::process::exit(if fd_is_open(fd) && fd_is_pipe(fd) { 42 } else { 0 });
        }
        std::process::exit(0);
    }
}

fn stranger_spawn(target: c_int) -> Option<std::process::Child> {
    let exe = std::env::current_exe().ok()?;
    Command::new(exe)
        .args(["--exact", "m4_checkfd_helper", "--nocapture", "--ignored"])
        .env(TARGET_ENV, target.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

fn run_race(gated: bool, window: Duration, max_spawns: usize, max_time: Duration) -> (usize, usize) {
    let current: Arc<AtomicI32> = Arc::new(AtomicI32::new(-1));
    let stop = Arc::new(AtomicBool::new(false));
    let gate: Arc<Mutex<()>> = Arc::new(Mutex::new(()));
    let creator = {
        let current = Arc::clone(&current);
        let stop = Arc::clone(&stop);
        let gate = Arc::clone(&gate);
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let (r, w) = {
                    let _g = if gated { Some(gate.lock().unwrap()) } else { None };
                    let pair = plain_pipe();
                    current.store(pair.0, Ordering::Relaxed);
                    std::thread::sleep(window); // the non-atomic window
                    assert!(set_cloexec(pair.0) && set_cloexec(pair.1));
                    pair
                };
                std::thread::sleep(Duration::from_micros(500));
                unsafe {
                    libc::close(r);
                    libc::close(w);
                }
                current.store(-1, Ordering::Relaxed);
            }
        })
    };
    let t0 = Instant::now();
    let (mut spawns, mut captures) = (0usize, 0usize);
    while spawns < max_spawns && t0.elapsed() < max_time {
        let target = current.load(Ordering::Relaxed);
        if target < 3 {
            std::thread::sleep(Duration::from_micros(200));
            continue;
        }
        let spawned = {
            let _g = if gated { Some(gate.lock().unwrap()) } else { None };
            stranger_spawn(target)
        };
        if let Some(mut child) = spawned {
            spawns += 1;
            if let Ok(status) = child.wait() {
                if status.code() == Some(42) {
                    captures += 1;
                }
            }
        }
    }
    stop.store(true, Ordering::Relaxed);
    let _ = creator.join();
    (spawns, captures)
}

fn eof_delay(cloexec: bool) -> Duration {
    let (r, w) = plain_pipe();
    if cloexec {
        assert!(set_cloexec(r) && set_cloexec(w));
    }
    let t0 = Instant::now();
    let mut child = Command::new("/bin/sh")
        .args(["-c", "sleep 1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn /bin/sh failed");
    unsafe { libc::close(w) };
    // Poll the read end for EOF (read returns 0).
    let deadline = Duration::from_secs(5);
    let eof_at;
    loop {
        let mut pfd: libc::pollfd = unsafe { std::mem::zeroed() };
        pfd.fd = r;
        pfd.events = libc::POLLIN;
        let rc = unsafe { libc::poll(&mut pfd, 1, 100) };
        if rc > 0 {
            let mut b: [u8; 1] = [0];
            let n = unsafe { libc::read(r, b.as_mut_ptr() as *mut c_void, 1) };
            if n == 0 {
                eof_at = t0.elapsed();
                break;
            }
        }
        if t0.elapsed() > deadline {
            eof_at = t0.elapsed();
            break;
        }
    }
    let _ = child.wait();
    unsafe { libc::close(r) };
    eof_at
}

#[test]
#[ignore]
fn m4_reverse_inheritance() {
    // Unsafe positive control: a permanently non-CLOEXEC pipe must
    // be captured by (nearly) every stranger.
    let (r, w) = plain_pipe();
    let (mut ctl_spawns, mut ctl_captures) = (0usize, 0usize);
    for _ in 0..15 {
        if let Some(mut child) = stranger_spawn(r) {
            ctl_spawns += 1;
            if child.wait().map(|s| s.code() == Some(42)).unwrap_or(false) {
                ctl_captures += 1;
            }
        }
    }
    println!("M4 positive control: {ctl_captures}/{ctl_spawns} captures (pipe fd {r} held non-CLOEXEC)");
    assert!(ctl_captures >= ctl_spawns.saturating_sub(2), "positive control must capture");
    unsafe {
        libc::close(r);
        libc::close(w);
    }

    // Ungated race: pipe() -> 2 ms window -> fcntl CLOEXEC.
    let (spawns, captures) = run_race(false, Duration::from_millis(2), 300, Duration::from_secs(30));
    println!("M4 ungated race: {captures}/{spawns} captures");
    assert!(captures >= 1, "the non-atomic window must reproduce on native macOS");

    // Gated race (scratch gate): creator holds the mutex across
    // pipe+window+fcntl; strangers hold it across spawn only.
    let (gspawns, gcaptures) = run_race(true, Duration::from_millis(2), 200, Duration::from_secs(30));
    println!("M4 gated race: {gcaptures}/{gspawns} captures");
    assert_eq!(gcaptures, 0, "the shared launch gate must close the tested race");
    assert!(gspawns >= 50, "gated run must have enough spawns to mean something: {gspawns}");

    // Concrete harm: an inherited writer delays EOF.
    let slow = eof_delay(false);
    let fast = eof_delay(true);
    println!("M4 EOF delay: non-CLOEXEC writer {slow:?} vs CLOEXEC writer {fast:?}");
    assert!(slow >= Duration::from_millis(900), "inherited writer must delay EOF ~1s: {slow:?}");
    assert!(fast < Duration::from_millis(500), "CLOEXEC writer must give prompt EOF: {fast:?}");
    println!("M4 DONE");
}

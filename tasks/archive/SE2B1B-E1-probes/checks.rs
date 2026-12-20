use test_seams as seam;
use windows_sys::Win32::Foundation::{
    DuplicateHandle, SetHandleInformation, DUPLICATE_SAME_ACCESS, HANDLE_FLAG_PROTECT_FROM_CLOSE,
};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::GetCurrentProcess;
const S: Duration = Duration::from_secs(3);
fn root() -> PathBuf {
    std::env::var_os("E1").unwrap().into()
}
fn fixture() -> PathBuf {
    root().join("fixture.exe")
}
fn dir() -> PathBuf {
    let p = root().join(format!(
        "case-{}-{}",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir(&p).unwrap();
    p
}
fn spec(p: &Path, args: &[&str]) -> WindowsProcessSpec {
    make_spec(
        ExecutionId(7),
        &fixture(),
        &args.iter().map(|x| x.to_string()).collect::<Vec<_>>(),
        p,
        &simple_env(),
        Duration::from_secs(6),
        test_child_stdio(),
    )
}
fn copy_handle(v: HANDLE) -> OwnedHandle {
    let mut d = ptr::null_mut();
    unsafe {
        let me = GetCurrentProcess();
        assert_ne!(
            DuplicateHandle(me, v, me, &mut d, 0, 0, DUPLICATE_SAME_ACCESS),
            0
        );
    }
    OwnedHandle::from_null_on_failure(d).unwrap()
}
fn protect(v: HANDLE, on: bool) {
    let mask = HANDLE_FLAG_PROTECT_FROM_CLOSE;
    assert_ne!(
        unsafe { SetHandleInformation(v, mask, if on { mask } else { 0 }) },
        0
    )
}
fn wait_gate() {
    let t = Instant::now();
    while !seam::pre_resume_barrier_entered() {
        assert!(t.elapsed() < S);
        thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn early() {
    for mode in [
        "cancel", "expired", "overflow", "relative", "cwd", "command", "env", "closed", "missing",
    ] {
        let r = WindowsOwnershipRegistry::new();
        let d = fresh_dispatch();
        let c = ExecControl::new();
        let mut s = spec(&dir(), &["marker"]);
        let (read, write) = create_pipe_pair();
        s.stdio.stdout.close().unwrap();
        s.stdio.stdout = write;
        let a = s.stdio.stdin_raw().unwrap();
        let b = s.stdio.stdout_raw().unwrap();
        match mode {
            "cancel" => c.cancel(),
            "expired" => s.timeout = Duration::ZERO,
            "overflow" => s.timeout = Duration::MAX,
            "relative" => s.application = "x".into(),
            "cwd" => s.cwd = "x".into(),
            "command" => s.command_line.clear(),
            "env" => s.environment_block.clear(),
            "closed" => {
                let _ = r.shutdown(Duration::ZERO);
            }
            _ => s.application = s.cwd.join("absent.exe"),
        };
        seam::reset_operation_counters();
        let run = execute_process(&r, d, s, c);
        let open = unsafe {
            PeekNamedPipe(
                read.raw().unwrap(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } != 0;
        if !open {
            assert_eq!(unsafe { GetLastError() }, ERROR_BROKEN_PIPE);
        }
        let n = seam::global_close_attempts();
        eprintln!(
            "E1 {mode} {:?} {:?} closes={n} open={:?} output_writer_alive={open} registry={}",
            run.result.outcome,
            run.result.cleanup,
            [handle_is_open(a), handle_is_open(b)],
            r.status_for_dispatch(d).is_some()
        );
        if n == 0 && open {
            close_manual(a);
            close_manual(b);
        }
        read.close().unwrap();
    }
}
#[test]
fn trees() {
    for mode in ["natural", "cancel", "timeout", "external", "query"] {
        let p = dir();
        let r = Arc::new(WindowsOwnershipRegistry::new());
        let d = fresh_dispatch();
        let c = ExecControl::new();
        let mut s = spec(&p, &["leader"]);
        if mode == "timeout" {
            s.timeout = Duration::from_millis(1500);
        }
        reset_process_seams();
        seam::arm_capture_spawn();
        let t = Instant::now();
        let (rx, th) = spawn_supervisor(r.clone(), d, s, c.clone());
        let cap = wait_captured_spawn(S);
        let job = copy_handle(cap.job as HANDLE);
        let j = job.raw().unwrap();
        let procs = ["leader", "child", "grandchild"]
            .map(|name| TestProcess::open(read_pid(&p.join(name))));
        for proc in &procs {
            assert!(proc.is_alive());
            assert_eq!(process_is_in_job(proc.raw(), j), Ok(true));
        }
        assert_eq!(query_job_active_processes(j), Ok(3));
        let ready = t.elapsed();
        let expected = match mode {
            "natural" | "query" => {
                if mode == "query" {
                    seam::arm_job_query_failure(5, 1);
                }
                fs::write(p.join("go"), "go").unwrap();
                ExecOutcome::Exited(27)
            }
            "external" => {
                assert_ne!(unsafe { TerminateProcess(procs[0].raw(), 71) }, 0);
                ExecOutcome::Exited(71)
            }
            "cancel" => {
                c.cancel();
                ExecOutcome::Cancelled
            }
            _ => ExecOutcome::TimedOut,
        };
        let run = await_supervisor(rx, th, S);
        let elapsed = t.elapsed();
        let at = procs
            .each_ref()
            .map(|x| wait_process_handle(x.raw(), 0).unwrap());
        let zero = query_job_active_processes(j).unwrap();
        assert_eq!(zero, 0);
        assert!(at[0]);
        for proc in &procs {
            assert!(proc.wait_signaled(S));
        }
        assert_eq!(run.result.outcome, expected);
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        if mode == "timeout" {
            assert!(elapsed >= Duration::from_millis(1500));
        }
        eprintln!("E1 {mode} ready={ready:?} 3 live verified, elapsed={elapsed:?} winner={expected:?} return signals={at:?} active={zero} eventual=3 job_kills={} attempts={}",seam::terminate_job_calls(),r.status_for_dispatch(d).unwrap().attempts);
        job.close().unwrap();
    }
}
#[test]
fn codes_and_inheritance() {
    let r = WindowsOwnershipRegistry::new();
    for code in [259u32, 0xC1234567] {
        let s = spec(&dir(), &["exit", &code.to_string()]);
        let run = execute_process(&r, fresh_dispatch(), s, ExecControl::new());
        assert_eq!(run.result.outcome, ExecOutcome::Exited(code as i32));
        eprintln!("E1 {code:#x} {:?}", run.result.outcome);
    }
    let event = create_event_handle();
    let raw = event.raw().unwrap();
    let n = (raw as usize).to_string();
    assert_ne!(
        unsafe { SetHandleInformation(raw, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) },
        0
    );
    let mut s = spec(&dir(), &["event", &n, "stdio"]);
    let (read, write) = create_pipe_pair();
    s.stdio.stdout.close().unwrap();
    s.stdio.stdout = write;
    let run = execute_process(&r, fresh_dispatch(), s, ExecControl::new());
    assert_eq!(run.result.outcome, ExecOutcome::Exited(11));
    assert_eq!(unsafe { WaitForSingleObject(raw, 0) }, WAIT_TIMEOUT);
    let bytes = read_pipe_to_eof(read.raw().unwrap());
    read.close().unwrap();
    assert_eq!(bytes, b"stdin-eof:stdout:stderr");
    // Same inheritable event, same helper and number. List the event in place of stdin for the positive control.
    let mut s = spec(&dir(), &["event", &n]);
    s.stdio.stdin.close().unwrap();
    s.stdio.stdin = event;
    let observer = copy_handle(raw);
    let run = execute_process(&r, fresh_dispatch(), s, ExecControl::new());
    assert_eq!(run.result.outcome, ExecOutcome::Exited(12));
    assert_eq!(
        unsafe { WaitForSingleObject(observer.raw().unwrap(), 0) },
        WAIT_OBJECT_0
    );
    observer.close().unwrap();
    eprintln!("E1 unlisted event clear, listed same event set, stdin EOF + merged stdout/stderr");
}

fn suspended(
    r: &WindowsOwnershipRegistry,
    d: DispatchId,
    p: &Path,
    job: OwnedHandle,
) -> PublishedProcess {
    let pre = r
        .reserve_pre_creation(d, ExecutionId(7), ExecControl::new())
        .unwrap();
    let slot = pre.arm_process_output_slot_with_setup(job, test_child_stdio());
    let exe = validate_absolute_path(&fixture()).unwrap();
    let cwd = validate_absolute_path(p).unwrap();
    let mut cmd = command_line(&fixture(), &["marker".into()]);
    let env = environment_block(&simple_env());
    let mut si = STARTUPINFOW::default();
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    slot.acquire_process(|out| unsafe {
        CreateProcessW(
            exe.as_ptr(),
            cmd.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            env.as_ptr().cast(),
            cwd.as_ptr(),
            &si,
            out,
        ) != 0
    })
    .expect("suspended creation")
}
#[test]
fn quota() {
    use std::os::windows::io::AsRawHandle;
    let p = dir();
    let r = WindowsOwnershipRegistry::new();
    let d = fresh_dispatch();
    let control_dir = dir();
    assert!(Command::new(fixture())
        .current_dir(&control_dir)
        .arg("marker")
        .status()
        .unwrap()
        .success());
    assert!(control_dir.join("marker").exists());
    let mut filler = Command::new(fixture())
        .arg("filler")
        .current_dir(&p)
        .spawn()
        .unwrap();
    assert_eq!(read_pid(&p.join("filler")), filler.id());
    let job = create_private_job().unwrap();
    let j = job.raw().unwrap();
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    info.BasicLimitInformation.ActiveProcessLimit = 1;
    unsafe {
        assert_ne!(
            SetInformationJobObject(
                j,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32
            ),
            0
        );
        assert_ne!(AssignProcessToJobObject(j, filler.as_raw_handle()), 0);
    }
    assert_eq!(query_job_active_processes(j), Ok(1));
    let mut x = suspended(&r, d, &p, job);
    let proc = copy_handle(x.process_handle().unwrap());
    let v = proc.raw().unwrap();
    assert_eq!(wait_process_handle(v, 0), Ok(false));
    assert_eq!(process_is_in_job(v, j), Ok(false));
    reset_process_seams();
    let o = supervise_published_process(&mut x, &ExecControl::new(), Instant::now() + S);
    assert_eq!(seam::assign_calls(), 1);
    assert_eq!(seam::resume_calls(), 0);
    assert_eq!(o.assignment_state, AssignmentState::Failed);
    assert_eq!(o.resume_state, ResumeState::NotAttempted);
    assert_eq!(o.attempt.disposition, BackendDisposition::Reclaimed);
    assert_eq!(wait_process_handle(v, 0), Ok(true));
    assert_eq!(query_job_active_processes(j), Ok(0));
    assert!(!p.join("marker").exists());
    eprintln!("E1 suspended success -> actual assignment {:?}, resume=0, target signaled, code={:?}, active=0 filler={:?} direct_kills={} job_kills={}",o.outcome,exit_code_of_process(v),filler.wait(),seam::terminate_process_calls(),seam::terminate_job_calls());
    x.settle(None, None);
    proc.close().unwrap();
}
#[test]
fn restrictive() {
    let j = create_parent_limit_one_job();
    assert_ne!(
        unsafe { AssignProcessToJobObject(j.raw().unwrap(), GetCurrentProcess()) },
        0
    );
    let r = WindowsOwnershipRegistry::new();
    let p = dir();
    seam::arm_capture_spawn();
    let out = execute_process(
        &r,
        fresh_dispatch(),
        spec(&p, &["marker"]),
        ExecControl::new(),
    );
    eprintln!(
        "E1 restrictive {:?} created={} assign={} resume={}",
        out.result.outcome,
        seam::captured_spawn().is_some(),
        seam::assign_calls(),
        seam::resume_calls()
    );
    assert!(!p.join("marker").exists());
    j.close().unwrap();
}
#[test]
fn final_gate() {
    for mode in ["both", "expiry", "external"] {
        let p = dir();
        let r = Arc::new(WindowsOwnershipRegistry::new());
        let c = ExecControl::new();
        let mut s = spec(&p, &["marker"]);
        s.timeout = Duration::from_millis(400);
        reset_process_seams();
        seam::arm_capture_spawn();
        seam::arm_pre_resume_barrier();
        let (rx, th) = spawn_supervisor(r, fresh_dispatch(), s, c.clone());
        wait_gate();
        let proc = copy_handle(seam::captured_spawn().unwrap().process as HANDLE);
        if mode == "external" {
            assert_ne!(unsafe { TerminateProcess(proc.raw().unwrap(), 73) }, 0);
            assert_eq!(wait_process_handle(proc.raw().unwrap(), 1500), Ok(true));
        } else {
            thread::sleep(Duration::from_millis(430));
            if mode == "both" {
                c.cancel();
            }
        }
        seam::release_pre_resume_barrier();
        let out = await_supervisor(rx, th, S);
        assert!(!p.join("marker").exists());
        assert_eq!(out.result.cleanup, CleanupStatus::Complete);
        if mode != "external" {
            assert_eq!(seam::resume_calls(), 0);
            assert_eq!(
                out.result.outcome,
                if mode == "both" {
                    ExecOutcome::Cancelled
                } else {
                    ExecOutcome::TimedOut
                }
            );
        }
        eprintln!(
            "E1 gate {mode}: {:?} {:?}, signaled={:?}",
            out.result.outcome,
            out.resume_state,
            wait_process_handle(proc.raw().unwrap(), 0)
        );
        proc.close().unwrap();
    }
}
#[test]
fn panic_unresolved() {
    let p = dir();
    let r = WindowsOwnershipRegistry::new();
    let d = fresh_dispatch();
    let s = spec(&p, &["marker"]);
    reset_process_seams();
    seam::arm_capture_spawn();
    seam::arm_job_query_failure(5, usize::MAX);
    seam::arm_panic_after_acquisition_success();
    let err = catch_unwind(AssertUnwindSafe(|| {
        execute_process(&r, d, s, ExecControl::new())
    }))
    .unwrap_err();
    assert!(err
        .downcast_ref::<&str>()
        .unwrap()
        .contains("after confirmed"));
    let cap = seam::captured_spawn().unwrap();
    let v = cap.process as HANDLE;
    let before = r.status_for_dispatch(d).unwrap();
    assert_eq!(before.phase, CustodyPhase::Failed);
    assert!(handle_is_open(v) && handle_is_open(cap.job as HANDLE));
    assert!(!p.join("marker").exists());
    let alive = wait_process_handle(v, 0).unwrap();
    let kills = seam::terminate_process_calls();
    let a = r.abandon(before.custody_id).unwrap();
    assert_eq!(a.phase, CustodyPhase::Abandoned);
    assert_eq!(seam::terminate_process_calls(), kills);
    assert_eq!(seam::terminate_job_calls(), 0);
    assert!(!handle_is_open(v) && !handle_is_open(cap.job as HANDLE));
    eprintln!("E1 confirmed panic => {:?} attempts={} signaled={alive} termination calls={kills} -> {:?} no retry",before.phase,before.attempts,a.phase);
}
#[test]
fn reclaim() {
    let p = dir();
    let r = WindowsOwnershipRegistry::new();
    let d = fresh_dispatch();
    seam::arm_job_query_failure(5, usize::MAX);
    let run = execute_process(&r, d, spec(&p, &["exit", "31"]), ExecControl::new());
    assert_eq!(run.result.outcome, ExecOutcome::Exited(31));
    let id = run.result.custody_id.unwrap();
    let first = r.status(id).unwrap();
    seam::clear_job_query_failure();
    let last = wait_for_phase(&r, d, CustodyPhase::Reclaimed);
    let kills = seam::terminate_job_calls();
    thread::sleep(Duration::from_millis(100));
    assert_eq!(seam::terminate_job_calls(), kills);
    eprintln!(
        "E1 withheld query {:?} first={:?} final={:?} cumulative={} job_calls={kills}",
        run.result.cleanup, first.phase, last.phase, last.attempts
    );
}
#[test]
fn lost() {
    let p = dir();
    let r = WindowsOwnershipRegistry::new();
    let d = fresh_dispatch();
    seam::arm_capture_spawn();
    seam::arm_job_query_failure(ERROR_INVALID_HANDLE, usize::MAX);
    seam::arm_cancel_at(seam::STAGE_AFTER_CREATION);
    let run = execute_process(&r, d, spec(&p, &["marker"]), ExecControl::new());
    let cap = seam::captured_spawn().unwrap();
    let proc = copy_handle(cap.process as HANDLE);
    let v = proc.raw().unwrap();
    let report = r.status_for_dispatch(d).unwrap();
    assert_eq!(report.phase, CustodyPhase::OwnershipLost);
    r.abandon(report.custody_id).unwrap();
    let still_live = !wait_process_handle(v, 100).unwrap();
    eprintln!("E1 loss unassigned {:?} cumulative={} process_kills={} job_kills={} live_after_abandon={still_live} lost_slot_open={}",run.result.cleanup,report.attempts,seam::terminate_process_calls(),seam::terminate_job_calls(),handle_is_open(cap.job as HANDLE));
    if still_live {
        assert_ne!(unsafe { TerminateProcess(v, 88) }, 0);
        assert!(wait_process_handle(v, 2000).unwrap());
    }
    proc.close().unwrap();
    close_manual(cap.job as HANDLE);
}

#[test]
fn proof() {
    for assigned in [false, true] {
        let r = WindowsOwnershipRegistry::new();
        let d = fresh_dispatch();
        let mut x = suspended(&r, d, &dir(), create_private_job().unwrap());
        let l = x.lease.as_mut().unwrap();
        if assigned {
            assert_ne!(
                unsafe { AssignProcessToJobObject(l.job_raw().unwrap(), l.process_raw().unwrap()) },
                0
            );
        }
        l.assignment = AssignmentState::AttemptedUnknown;
        let a = cleanup_windows_lease(l, S);
        assert_eq!(a.disposition, BackendDisposition::Reclaimed);
        let n = (seam::terminate_job_calls(), seam::terminate_process_calls());
        seam::arm_job_query_failure(5, 1);
        let b = WindowsBackend.attempt(l, S);
        assert_eq!(seam::take_job_query_failure(), Some(5));
        assert_eq!(
            n,
            (seam::terminate_job_calls(), seam::terminate_process_calls())
        );
        eprintln!(
            "E1 unknown actual={assigned} resolved={:?}, cached {:?}, no requery or termination",
            l.assignment, b.disposition
        );
        x.settle(None, None);
    }
}
#[test]
fn close_error() {
    for mode in ["stdio", "job"] {
        let p = dir();
        let r = Arc::new(WindowsOwnershipRegistry::new());
        let d = fresh_dispatch();
        let s = spec(&p, &["marker"]);
        let mut raw = s.stdio.stdout_raw().unwrap();
        reset_process_seams();
        seam::arm_capture_spawn();
        if mode == "stdio" {
            protect(raw, true);
        } else {
            seam::arm_pre_resume_barrier();
        }
        let (rx, th) = spawn_supervisor(r.clone(), d, s, ExecControl::new());
        if mode == "job" {
            wait_gate();
            raw = seam::captured_spawn().unwrap().job as HANDLE;
            protect(raw, true);
            seam::release_pre_resume_barrier();
        }
        let out = await_supervisor(rx, th, S);
        let entry = r.status_for_dispatch(d).unwrap();
        if let Some(id) = out.result.custody_id {
            let _ = r.abandon(id);
        }
        eprintln!(
            "E1 protected {mode} cleanup={:?} phase={:?} after disposition open={}",
            out.result.cleanup,
            entry.phase,
            handle_is_open(raw)
        );
        if handle_is_open(raw) {
            protect(raw, false);
            close_manual(raw);
        }
    }
}
#[test]
fn empty() {
    let mut empty = WindowsLease::empty();
    let a = WindowsBackend.attempt(&mut empty, S);
    let o = WindowsBackend.observe(&empty);
    let r = WindowsOwnershipRegistry::new();
    let d = fresh_dispatch();
    let pre = r
        .reserve_pre_creation(d, ExecutionId(7), ExecControl::new())
        .unwrap();
    pre.reservation.mark_post_fork();
    pre.reservation.settle(empty, None, None);
    let s = r.status_for_dispatch(d).unwrap();
    eprintln!("E1 synthetic empty attempt={:?} observe={:?} observed_exit={} registry={:?} exit={} members={:?}",a.disposition,o.state,o.leader_exit_known,s.phase,s.leader_exit_known,s.live_members);
}
#[test]
fn no_code() {
    std::env::set_var("E1_FAULT", "exit_code_of_process");
    let r = WindowsOwnershipRegistry::new();
    let d = fresh_dispatch();
    seam::arm_assignment_failure(5);
    let out = execute_process(&r, d, spec(&dir(), &["marker"]), ExecControl::new());
    eprintln!(
        "E1 withheld exit code {:?} leader_signal={} cleanup={:?} phase={:?}",
        out.result.outcome,
        out.leader_exit_known,
        out.result.cleanup,
        r.status_for_dispatch(d).unwrap().phase
    );
}
#[test]
fn no_kill() {
    std::env::set_var("E1_FAULT", "terminate_process_handle");
    let r = WindowsOwnershipRegistry::new();
    let d = fresh_dispatch();
    seam::arm_assignment_failure(5);
    seam::arm_capture_spawn();
    let out = execute_process(&r, d, spec(&dir(), &["marker"]), ExecControl::new());
    let cap = seam::captured_spawn().unwrap();
    let v = cap.process as HANDLE;
    eprintln!(
        "E1 withheld terminate {:?} process_live={} job_active={:?}",
        out.result.cleanup,
        !wait_process_handle(v, 0).unwrap(),
        query_job_active_processes(cap.job as HANDLE)
    );
    let observer = copy_handle(v);
    let v = observer.raw().unwrap();
    assert_ne!(unsafe { TerminateProcess(v, 89) }, 0);
    assert!(wait_process_handle(v, 2000).unwrap());
    wait_for_phase(&r, d, CustodyPhase::Reclaimed);
    observer.close().unwrap();
}
#[test]
fn double_panic() {
    std::env::set_var("E1_FAULT", "query_job_active_processes");
    let r = WindowsOwnershipRegistry::new();
    let d = fresh_dispatch();
    seam::arm_panic_after_acquisition_success();
    let e = catch_unwind(AssertUnwindSafe(|| {
        execute_process(&r, d, spec(&dir(), &["marker"]), ExecControl::new())
    }));
    eprintln!(
        "E1 survived={} status={:?}",
        e.is_err(),
        r.status_for_dispatch(d)
    );
}

#[test]
fn terminal_panic() {
    let r = WindowsOwnershipRegistry::new();
    let mut x = suspended(&r, fresh_dispatch(), &dir(), create_private_job().unwrap());
    let lease = x.lease.as_mut().unwrap();
    assert_eq!(
        cleanup_windows_lease(lease, S).disposition,
        BackendDisposition::Reclaimed
    );
    let raw = lease.process_raw().unwrap();
    // Catch at the same borrowed-lease boundary as the core. Inspect the lease directly.
    std::env::set_var("E1_FAULT", "close_handle_once");
    let err = catch_unwind(AssertUnwindSafe(|| WindowsBackend.release_reclaimed(lease)));
    std::env::remove_var("E1_FAULT");
    eprintln!(
        "E1 release panic={} exact handle open={} retained in lease={} job still owned={}",
        err.is_err(),
        handle_is_open(raw),
        lease.process_raw() == Some(raw),
        lease.job_raw().is_some()
    );
    if lease.process_raw().is_none() && handle_is_open(raw) {
        close_manual(raw);
    }
    // Test teardown, outside registry terminal-hook processing.
    x.settle(None, None);
}

#[test]
fn published_panic() {
    let r = WindowsOwnershipRegistry::new();
    let d = fresh_dispatch();
    let s = spec(&dir(), &["marker"]);
    seam::arm_capture_spawn();
    std::env::set_var("E1_FAULT", "query_job_active_processes");
    let err = catch_unwind(AssertUnwindSafe(|| {
        execute_process(&r, d, s, ExecControl::new())
    }));
    let cap = seam::captured_spawn().unwrap();
    let phase = r.status_for_dispatch(d).unwrap();
    eprintln!(
        "E1 published panic={} phase={:?} process and job retained={} attempts={}",
        err.is_err(),
        phase.phase,
        handle_is_open(cap.process as HANDLE) && handle_is_open(cap.job as HANDLE),
        phase.attempts
    );
    r.abandon(phase.custody_id).unwrap();
}

#[test]
fn reduced_rights() {
    for (mode, rights) in [
        ("no-terminate", PROCESS_QUERY_LIMITED_INFORMATION),
        ("no-code", PROCESS_TERMINATE),
    ] {
        let r = WindowsOwnershipRegistry::new();
        let p = dir();
        let mut x = suspended(&r, fresh_dispatch(), &p, create_private_job().unwrap());
        let lease = x.lease.as_mut().unwrap();
        let owner = lease.process.take().unwrap();
        let original = owner.raw().unwrap();
        let mut reduced = ptr::null_mut();
        unsafe {
            let me = GetCurrentProcess();
            assert_ne!(
                DuplicateHandle(
                    me,
                    original,
                    me,
                    &mut reduced,
                    PROCESS_SYNCHRONIZE | rights,
                    0,
                    0
                ),
                0
            );
        }
        lease.process = Some(
            OwnedHandle::from_null_on_failure(reduced)
                .unwrap()
                .into_settlement(),
        );
        let a = cleanup_windows_lease(lease, TERMINATION_SETTLEMENT_BOUND);
        let live = !wait_process_handle(original, 0).unwrap();
        let error = if live {
            terminate_process_handle(reduced).unwrap_err()
        } else {
            exit_code_of_process(reduced).unwrap_err()
        };
        eprintln!("E1 restricted {mode} native error={error} disposition={:?} live={live} signal={} code={:?} members={:?} error={:?}",a.disposition,a.leader_exit_known,lease.leader_exit_code,a.live_members,lease.last_error);
        assert_eq!(error, 5);
        if live {
            terminate_process_handle(original).unwrap();
            assert!(wait_process_handle(original, 1500).unwrap());
        }
        assert!(!p.join("marker").exists());
        if a.disposition != BackendDisposition::Reclaimed {
            lease
                .process
                .as_mut()
                .unwrap()
                .close_after_terminal_transition()
                .unwrap();
            lease.process = Some(owner);
            assert_eq!(
                cleanup_windows_lease(lease, S).disposition,
                BackendDisposition::Reclaimed
            );
        } else {
            let mut owner = owner;
            owner.close_after_terminal_transition().unwrap();
        }
        x.settle(None, None);
    }
}

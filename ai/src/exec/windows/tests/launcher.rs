//! Exercise both inheritance directions in isolated processes. No other
//! test may spawn unrestricted children or change handle counts mid-probe.
use super::*;
use crate::exec::custody::ResourceState;
use crate::launch::{launch, windows::launch_observed, Console, Environment, LaunchSpec, Stdio};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle as LocalHandle};
use windows_sys::Win32::Foundation::{
    CompareObjectHandles, DuplicateHandle, DUPLICATE_SAME_ACCESS,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, SetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessHandleCount, PROCESS_DUP_HANDLE,
};

const BOUND: Duration = Duration::from_secs(3);

fn isolated(test: &str, body: impl FnOnce()) {
    let _guard = fixture_guard();
    let name = format!("exec::windows::tests::launcher::{test}");
    if std::env::var("GEV_CUSTODY_CHILD").as_deref() != Ok(&name) {
        return registered::isolated(&name, Duration::from_secs(20));
    }
    helper_exe(); // Compile before exposing any inheritable handles.
    body();
}

#[test]
fn kill_leaves_descendant_alive_and_drop_leaves_child_alive() {
    isolated(
        "kill_leaves_descendant_alive_and_drop_leaves_child_alive",
        || {
            let dir = temp_dir("direct-child");
            let mut request = host(&[
                "leader_descendant",
                "parent",
                "descendant",
                "ready",
                "started",
                "release",
            ]);
            request.cwd = Some(dir.clone());
            let mut leader = launch(request).unwrap();
            wait_for_file(&dir.join("started"), BOUND);
            assert_eq!(read_pid(&dir.join("parent")), leader.id());
            let descendant = TestProcess::open(read_pid(&dir.join("descendant")));
            leader.kill().unwrap();
            assert_eq!(leader.wait().unwrap().code(), Some(1));
            assert!(descendant.is_alive());

            let child = launch(host(&["silent", "8000"])).unwrap();
            let witness = TestProcess::open(child.id());
            drop(child);
            assert!(!witness.wait_signaled(Duration::from_millis(100)));
            // Fixture witnesses terminate and wait for the two surviving helpers.
            for process in [descendant, witness] {
                assert_ne!(unsafe { TerminateProcess(process.raw(), 1) }, 0);
                assert!(process.wait_signaled(BOUND));
            }
        },
    );
}

fn handle_count() -> u32 {
    let mut count = 0;
    assert_ne!(
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) },
        0
    );
    count
}

struct RestoreStream(u32, HANDLE);

impl RestoreStream {
    // Only used in a dedicated child, with no other test touching stdio.
    fn replace(which: u32, handle: HANDLE) -> Self {
        let original = unsafe { GetStdHandle(which) };
        assert_ne!(unsafe { SetStdHandle(which, handle) }, 0);
        Self(which, original)
    }
}

impl Drop for RestoreStream {
    fn drop(&mut self) {
        assert_ne!(unsafe { SetStdHandle(self.0, self.1) }, 0);
    }
}

#[test]
fn no_parent_streams_disables_handle_inheritance() {
    isolated("no_parent_streams_disables_handle_inheritance", || {
        let (read, write) = create_pipe_pair();
        let writer = write.raw().unwrap();
        assert_ne!(
            unsafe {
                windows_sys::Win32::Foundation::SetHandleInformation(
                    writer,
                    HANDLE_FLAG_INHERIT,
                    HANDLE_FLAG_INHERIT,
                )
            },
            0
        );
        let mut request = host(&["silent", "8000"]);
        request.stdin = Stdio::Inherit;
        request.stdout = Stdio::Inherit;
        request.stderr = Stdio::Inherit;
        let streams = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .map(|id| RestoreStream::replace(id, ptr::null_mut()));
        let result = launch_observed(request, |handles| {
            assert!(handles.is_empty());
            Ok(())
        });
        drop(streams);
        let mut child = result.unwrap();
        check_inheritance(child.id(), &[writer], false);
        write.close().unwrap();
        read.close().unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    });
}

#[test]
fn success_and_failures_restore_handle_table_and_release_writers() {
    isolated(
        "success_and_failures_restore_handle_table_and_release_writers",
        || {
            let dir = temp_dir("launcher-failure");
            let marker = dir.join("unexpected-child");
            let mut request = host(&["marker_run", marker.to_str().unwrap(), "pid", "ready", "1"]);
            request.cwd = Some(dir.clone());
            let capture = || {
                let mut observed = Vec::new();
                let child = launch_observed(host(&["merged"]), |handles| {
                    observed.extend_from_slice(handles);
                    Ok(())
                })
                .unwrap();
                assert_eq!(observed.len(), 3);
                assert!(observed.into_iter().all(|raw| !handle_is_open(raw)));
                let output = child.wait_with_output().unwrap();
                assert_eq!(output.status.code(), Some(259));
                assert_eq!(output.stdout, b"eof:stdout:sec");
                assert_eq!(output.stderr, b"ret:stderr");
            };
            capture(); // Warm up the standard library's worker-thread support.
                       // Warm up the OS missing-image path independently of our launcher.
            let missing = dir.join("missing.exe");
            let before = handle_count();
            let reference = Command::new(&missing).spawn().unwrap_err();
            assert_eq!(reference.raw_os_error(), Some(2));
            let baseline = handle_count();
            eprintln!("Command missing image: {before} -> {baseline}");
            capture();
            assert_eq!(handle_count(), baseline);

            // Force a real DuplicateHandle failure *after* stdin and stdout
            // duplicates have been acquired, before building the attribute list.
            let mut partial = request.clone();
            partial.stderr = Stdio::Inherit;
            let invalid = 0x70000000usize as HANDLE;
            assert!(!handle_is_open(invalid));
            let stream = RestoreStream::replace(STD_ERROR_HANDLE, invalid);
            let result = launch(partial);
            drop(stream);
            assert_eq!(
                result.err().unwrap().raw_os_error(),
                Some(ERROR_INVALID_HANDLE as i32)
            );
            assert_eq!(handle_count(), baseline);

            for injected in [true, false, true, false] {
                let (read, write) = io::pipe().unwrap();
                let stream = RestoreStream::replace(STD_OUTPUT_HANDLE, write.as_raw_handle());
                let mut spec = request.clone();
                spec.stdout = Stdio::Inherit;
                if !injected {
                    spec.program = missing.clone();
                }
                let mut observed = Vec::new();
                let result = launch_observed(spec, |handles| {
                    assert_eq!(handles.len(), 3);
                    for &copy in handles {
                        assert_ne!(flags(copy) & HANDLE_FLAG_INHERIT, 0);
                    }
                    assert_ne!(
                        unsafe { CompareObjectHandles(handles[1], write.as_raw_handle()) },
                        0
                    );
                    assert_eq!(flags(write.as_raw_handle()) & HANDLE_FLAG_INHERIT, 0);
                    observed.extend_from_slice(handles);
                    if injected {
                        return Err(io::Error::from_raw_os_error(5));
                    }
                    Ok(())
                });
                assert_eq!(
                    result.err().unwrap().raw_os_error(),
                    Some(if injected { 5 } else { 2 })
                );
                assert_eq!(observed.len(), 3);
                assert!(observed.into_iter().all(|raw| !handle_is_open(raw)));
                drop(stream);
                drop(write);
                // A surviving writer would leave this pipe connected.
                assert_eq!(
                    unsafe {
                        PeekNamedPipe(
                            read.as_raw_handle(),
                            ptr::null_mut(),
                            0,
                            ptr::null_mut(),
                            ptr::null_mut(),
                            ptr::null_mut(),
                        )
                    },
                    0
                );
                assert_eq!(unsafe { GetLastError() }, ERROR_BROKEN_PIPE);
                drop(read);
                assert_eq!(handle_count(), baseline);
            }
            assert!(!marker.exists());
        },
    );
}

fn host(args: &[&str]) -> LaunchSpec {
    LaunchSpec {
        program: helper_exe(),
        args: args.iter().map(Into::into).collect(),
        cwd: None,
        env: Environment::Inherit,
        stdin: Stdio::Pipe,
        stdout: Stdio::Pipe,
        stderr: Stdio::Pipe,
        console: Console::Parent,
    }
}

fn flags(handle: HANDLE) -> u32 {
    let mut flags = 0;
    assert_ne!(unsafe { GetHandleInformation(handle, &mut flags) }, 0);
    flags
}

// A numeric slot can be reused at child startup. Verify kernel object
// identity through a temporary, non-inheritable local duplicate.
fn check_inheritance(pid: u32, handles: &[HANDLE], expected: bool) {
    // SAFETY: live fixture child, and each successful output is owned once.
    unsafe {
        let process = OpenProcess(PROCESS_DUP_HANDLE, 0, pid);
        assert!(!process.is_null());
        let process = LocalHandle::from_raw_handle(process);
        for &handle in handles {
            assert_ne!(flags(handle) & HANDLE_FLAG_INHERIT, 0);
            let mut copy = ptr::null_mut();
            let ok = DuplicateHandle(
                process.as_raw_handle(),
                handle,
                GetCurrentProcess(),
                &mut copy,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            );
            let inherited = if ok == 0 {
                assert_eq!(GetLastError(), ERROR_INVALID_HANDLE);
                false
            } else {
                let copy = LocalHandle::from_raw_handle(copy);
                CompareObjectHandles(handle, copy.as_raw_handle()) != 0
            };
            assert_eq!(inherited, expected, "PID {pid}, handle {handle:?}");
        }
    }
}

#[test]
fn overlapping_handle_lists_exclude_each_other() {
    isolated("overlapping_handle_lists_exclude_each_other", || {
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let spec = registered::native_spec(dispatch, &["merged"], &temp_dir("overlap"));
        // The outer launch has all three duplicates exposed while the
        // executor actually creates its child on another thread.
        let mut outer = launch_observed(host(&["exit", "0"]), |copies| {
            assert_eq!(copies.len(), 3);
            let release = test_seams::pause_captured_spawn();
            let (rx, worker) =
                spawn_supervisor(registry.clone(), dispatch, spec, ExecControl::new());
            let captured = wait_captured_spawn(BOUND);
            let executor = [
                captured.child_stdin as HANDLE,
                captured.child_stdout as HANDLE,
            ];
            check_inheritance(captured.process_id, &executor, true);
            check_inheritance(captured.process_id, copies, false);

            // Now create another host child while the executor still owns
            // its inheritable stdin and verified merged-output writer.
            let mut unrelated = launch(host(&["silent", "8000"]))?;
            check_inheritance(unrelated.id(), &executor, false);
            check_inheritance(unrelated.id(), copies, false);
            release.send(()).unwrap();
            let run = await_supervisor(rx, worker, BOUND);
            assert_eq!(run.result.outcome, ExecOutcome::Exited(259));
            assert_eq!(run.result.cleanup, CleanupStatus::Complete);
            assert_eq!(run.result.output.text, "eof:stdout:secret:stderr");
            assert!(run.result.stream.unwrap().eof_reached);
            assert!(unrelated.try_wait()?.is_none());
            unrelated.kill()?;
            unrelated.wait()?;
            Ok(())
        })
        .unwrap();
        assert!(outer.wait().unwrap().success());
    });
}

// Keep the executor's native overlapped reader outside process-only
// supervision so we can check EOF on both sides of an ownership transition.
fn writer_spec(dispatch: DispatchId) -> (WindowsProcessSpec, ReaderLease, [HANDLE; 2]) {
    let mut reader = ReaderLease::fixture();
    reader.prepare().unwrap();
    let (stdin, input) = create_pipe_pair();
    input.close().unwrap();
    let stdio = WindowsChildStdio::new(stdin, reader.take_writer().unwrap());
    let handles = [stdio.stdin_raw().unwrap(), stdio.stdout_raw().unwrap()];
    let mut spec = registered::native_spec(dispatch, &["exit", "0"], &temp_dir("writer"));
    spec.stdio = Some(stdio);
    (spec, reader, handles)
}

fn assert_pending(reader: &mut ReaderLease) {
    assert_eq!(
        reader.turn(Instant::now() + BOUND, || false, |_| unreachable!()),
        reader::Turn::Pending
    );
    assert!(!reader.evidence().eof_reached);
}

fn assert_eof(mut reader: ReaderLease) {
    let result = reader.final_drain(Instant::now() + BOUND, |_| unreachable!());
    assert!(result.eof_reached, "{result:?}");
    reader.dispose();
    assert!(!reader.residual());
}

#[test]
fn unrestricted_control_alone_delays_executor_eof() {
    isolated("unrestricted_control_alone_delays_executor_eof", || {
        let registry = Arc::new(WindowsOwnershipRegistry::fixture());
        let dispatch = fresh_dispatch();
        let (spec, mut reader, handles) = writer_spec(dispatch);
        let release = test_seams::pause_captured_spawn();
        let (rx, worker) = spawn_supervisor(registry, dispatch, spec, ExecControl::new());
        let captured = wait_captured_spawn(BOUND);
        assert_eq!(captured.child_stdout as HANDLE, handles[1]);
        let mut restricted = launch(host(&["silent", "8000"])).unwrap();
        check_inheritance(restricted.id(), &handles, false);
        // Deliberate standard Windows launch with unrestricted inheritance.
        let mut control = Command::new(helper_exe())
            .args(["silent", "8000"])
            .spawn()
            .unwrap();
        check_inheritance(control.id(), &handles, true);
        release.send(()).unwrap();
        let run = await_supervisor(rx, worker, BOUND);
        assert_eq!(run.result.outcome, ExecOutcome::Exited(0));
        assert_eq!(run.result.cleanup, CleanupStatus::Complete);
        assert_pending(&mut reader);
        assert!(control.try_wait().unwrap().is_none());
        control.kill().unwrap();
        control.wait().unwrap();
        assert_eof(reader);
        assert!(restricted.try_wait().unwrap().is_none());
        restricted.kill().unwrap();
        restricted.wait().unwrap();
    });
}

#[test]
fn retained_assignment_failure_keeps_only_its_own_writer() {
    isolated(
        "retained_assignment_failure_keeps_only_its_own_writer",
        || {
            let registry = WindowsOwnershipRegistry::fixture();
            let dispatch = fresh_dispatch();
            let (mut spec, mut reader, handles) = writer_spec(dispatch);
            // Genuine CloseHandle rejections survive assignment failure, direct
            // process settlement, and the fixture's recorded terminal disposal.
            for handle in handles {
                protect_handle(handle, true);
            }
            test_seams::arm_assignment_failure(5);
            let run = execute_process(&registry, dispatch, &mut spec, ExecControl::new());
            assert_eq!(run.assignment_state, AssignmentState::Failed);
            assert!(matches!(run.result.cleanup, CleanupStatus::Failed(_)));
            assert!(run.leader_exit_known);
            let id = run.result.custody_id.unwrap();
            assert_eq!(registry.abandon(id).unwrap().phase, CustodyPhase::Abandoned);
            let deadline = Instant::now() + BOUND;
            while !registry.resources().iter().any(|r| {
                r.report.custody_id == id
                    && r.charged
                    && matches!(r.owner, ResourceState::Retained { .. })
            }) {
                assert!(Instant::now() < deadline, "missing retained lease");
                thread::sleep(Duration::from_millis(2));
            }

            let mut child = launch(host(&["silent", "8000"])).unwrap();
            check_inheritance(child.id(), &handles, false);
            assert_pending(&mut reader);
            assert!(registry
                .resources()
                .iter()
                .any(|r| r.report.custody_id == id && r.charged));
            let mut lease = registry.registry.take_fixture_lease(id).unwrap();
            assert_eq!(lease.child_stdin_raw(), Some(handles[0]));
            assert_eq!(lease.child_stdout_raw(), Some(handles[1]));
            for handle in handles {
                protect_handle(handle, false);
            }
            lease.close_child_handles_explicitly().unwrap();
            assert!(!lease.has_residual_ownership());
            assert_eof(reader);
            assert!(child.try_wait().unwrap().is_none());
            child.kill().unwrap();
            child.wait().unwrap();
        },
    );
}

use super::super::{
    test_seams,
    tests::{create_pipe_pair, fixture_guard},
    WindowsChildStdio,
};
use super::*;
use std::panic::{catch_unwind, AssertUnwindSafe};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetHandleInformation, SetHandleInformation, ERROR_ACCESS_DENIED,
    HANDLE_FLAG_INHERIT, HANDLE_FLAG_PROTECT_FROM_CLOSE,
};
use windows_sys::Win32::Storage::FileSystem::FILE_READ_DATA;
use windows_sys::Win32::System::Pipes::GetNamedPipeInfo;

fn pair() -> ReaderLease {
    let mut lease = ReaderLease::new();
    let peers = lease.prepare().expect("verified pipe");
    let pid = std::process::id();
    assert_eq!(
        peers,
        Peers {
            client: pid,
            server: pid
        }
    );
    lease
}

fn register_reader(
    lease: &mut ReaderLease,
) -> (
    super::super::WindowsOwnershipRegistry,
    super::super::PreCreationOwnership,
) {
    use crate::exec::{DispatchId, ExecControl, ExecutionId};
    let registry = super::super::WindowsOwnershipRegistry::with_capacity(1);
    let pre = registry
        .reserve_pre_creation(DispatchId::mint(), ExecutionId(1), ExecControl::new())
        .unwrap();
    lease.attach(&pre.reservation);
    pre.reservation.mark_post_fork();
    (registry, pre)
}

fn addresses(lease: &mut ReaderLease) -> (usize, usize) {
    let storage = &lease.reader().storage;
    (storage.operation as usize, storage.bytes as usize)
}

fn inherits(handle: HANDLE) -> bool {
    let mut flags = 0;
    assert_ne!(unsafe { GetHandleInformation(handle, &mut flags) }, 0);
    flags & HANDLE_FLAG_INHERIT != 0
}

#[test]
fn native_pair_identity_mode_and_child_only_inheritance() {
    let _fixture = fixture_guard();
    assert_ne!(pipe_name().unwrap(), pipe_name().unwrap());
    let mut lease = pair();
    let ends = &lease.reader().ends;
    let server = raw(&ends.server).unwrap();
    let event = raw(&ends.event).unwrap();
    let writer = raw(&ends.writer).unwrap();
    for handle in [server, event, writer] {
        assert!(!inherits(handle));
    }
    let (mut flags, mut instances) = (0, 0);
    checked(unsafe {
        GetNamedPipeInfo(
            server,
            &mut flags,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut instances,
        )
    })
    .unwrap();
    assert_eq!(instances, 1);
    assert_eq!(
        flags & windows_sys::Win32::System::Pipes::PIPE_TYPE_MESSAGE,
        0
    );
    assert_ne!(MODE & PIPE_REJECT_REMOTE_CLIENTS, 0);
    let (stdin, other) = create_pipe_pair();
    let mut stdio = WindowsChildStdio::new(stdin, lease.take_writer().unwrap());
    assert!(lease.take_writer().is_none());
    stdio.make_inheritable().unwrap();
    assert!(inherits(stdio.stdin_raw().unwrap()));
    assert!(inherits(writer));
    for handle in [server, event, other.raw().unwrap()] {
        assert!(!inherits(handle));
    }
    other.close().unwrap();
    stdio.close_explicitly().unwrap();
    lease.dispose();
    assert!(!lease.residual());
}

#[test]
fn native_occupied_name_never_opens_foreign_server_and_acl_denies_read() {
    let _fixture = fixture_guard();
    let name = pipe_name().unwrap();
    let mut owner = ReaderLease::new();
    create_server(&mut owner.reader().ends.server, &name).unwrap();
    let mut rejected = ReaderLease::new();
    assert!(matches!(
        rejected.prepare_named(&name, std::process::id()),
        Err(SetupError::Native(_))
    ));
    assert_eq!(rejected.disposal(), Disposal::default());
    assert!(!rejected.residual());
    let denied = unsafe {
        CreateFileW(
            name.as_ptr(),
            FILE_READ_DATA,
            0,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        )
    };
    assert_eq!(denied, INVALID_HANDLE_VALUE);
    assert_eq!(unsafe { GetLastError() }, ERROR_ACCESS_DENIED);
    // Positive control: the only client slot is still available.
    open_writer(&mut owner.reader().ends.writer, &name).unwrap();
    owner.dispose();
    assert!(!owner.residual());
}

#[test]
fn native_foreign_first_client() {
    use std::time::{Duration, Instant};
    if let Ok(name) = std::env::var("GEV_TEST_PIPE_CLIENT") {
        let nonce = name.strip_prefix(r"\\.\pipe\gev-").unwrap();
        assert!(nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit()));
        let mut writer = None;
        open_writer(
            &mut writer,
            &name.encode_utf16().chain([0]).collect::<Vec<_>>(),
        )
        .unwrap();
        std::fs::write("pid", std::process::id().to_string()).unwrap();
        std::fs::rename("pid", "ready").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !std::path::Path::new("release").exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        writer.unwrap().close().unwrap();
        return;
    }
    let _fixture = fixture_guard();
    let name = pipe_name().unwrap();
    let mut lease = ReaderLease::new();
    create_server(&mut lease.reader().ends.server, &name).unwrap();
    let path = String::from_utf16(&name[..name.len() - 1]).unwrap();
    super::super::tests::with_pipe_client(&path, |pid| {
        assert_ne!(pid, std::process::id());
        let mut client = 0;
        let server = raw(&lease.reader().ends.server).unwrap();
        checked(unsafe { GetNamedPipeClientProcessId(server, &mut client) }).unwrap();
        assert_eq!(client, pid);
        assert_eq!(
            lease.reader().connect_writer(&name, std::process::id()),
            Err(SetupError::Native(
                windows_sys::Win32::Foundation::ERROR_PIPE_BUSY
            ))
        );
        assert!(lease.take_writer().is_none());
        lease.dispose();
        assert_eq!(lease.disposal().server, Some(HandleCloseOutcome::Closed));
        assert!(!lease.residual());
    });
}

#[test]
fn native_reduced_privilege_logon_can_connect() {
    use windows_sys::Win32::Security::{
        CreateRestrictedToken, ImpersonateLoggedOnUser, RevertToSelf, DISABLE_MAX_PRIVILEGE,
        TOKEN_DUPLICATE, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let _fixture = fixture_guard();
    let mut token = ptr::null_mut();
    let mut reduced = ptr::null_mut();
    unsafe {
        checked(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_QUERY,
            &mut token,
        ))
        .unwrap();
        checked(CreateRestrictedToken(
            token,
            DISABLE_MAX_PRIVILEGE,
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            &mut reduced,
        ))
        .unwrap();
        checked(CloseHandle(token)).unwrap();
        checked(ImpersonateLoggedOnUser(reduced)).unwrap();
        let result = catch_unwind(AssertUnwindSafe(pair));
        checked(RevertToSelf()).unwrap();
        checked(CloseHandle(reduced)).unwrap();
        let mut lease = result.unwrap();
        lease.dispose();
        assert!(!lease.residual());
    }
}

#[test]
fn injected_pid_mismatch_disposes_both_ends_without_event() {
    let _fixture = fixture_guard();
    let mut lease = ReaderLease::new();
    let pid = std::process::id();
    assert_eq!(
        lease.prepare_named(&pipe_name().unwrap(), 0),
        Err(SetupError::Identity {
            client: pid,
            server: pid
        })
    );
    assert_eq!(
        lease.disposal(),
        Disposal {
            server: Some(HandleCloseOutcome::Closed),
            writer: Some(HandleCloseOutcome::Closed),
            event: None,
        }
    );
    assert!(!lease.residual());
    assert!(lease.take_writer().is_none());
    assert_eq!(lease.prepare(), Err(SetupError::AlreadyAttempted));
}

#[test]
fn native_protected_close_revalidates_and_unwind_deposits_actual_owner() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    let original = addresses(&mut lease);
    let server = raw(&lease.reader().ends.server).unwrap();
    let protect = HANDLE_FLAG_PROTECT_FROM_CLOSE;
    checked(unsafe { SetHandleInformation(server, protect, protect) }).unwrap();
    test_seams::reset_close_attempts();
    lease.dispose();
    assert!(matches!(
        lease.disposal().server,
        Some(HandleCloseOutcome::Rejected { .. })
    ));
    assert!(lease.residual());
    assert_eq!(test_seams::close_attempts(), 3);
    let (registry, pre) = register_reader(&mut lease);
    let id = pre.custody_id();
    let panic = catch_unwind(AssertUnwindSafe(move || {
        let _owner = lease;
        panic!("caller lost");
    }))
    .unwrap_err();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"caller lost"));
    let mut recovered = registry
        .registry
        .take_quarantined_fixture(id)
        .unwrap()
        .reader
        .unwrap();
    assert_eq!(addresses(&mut recovered), original);
    assert_eq!(raw(&recovered.reader().ends.server), Some(server));
    checked(unsafe { SetHandleInformation(server, protect, 0) }).unwrap();
    recovered.dispose();
    recovered.dispose();
    assert!(!recovered.residual());
    assert_eq!(test_seams::close_attempts(), 4);
}

#[test]
fn injected_interrupted_disposal_does_not_retry() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    let writer = raw(&lease.reader().ends.writer).unwrap();
    test_seams::reset_close_attempts();
    test_seams::arm_panic_before_close();
    assert!(catch_unwind(AssertUnwindSafe(|| lease.dispose())).is_err());
    assert_eq!(
        lease.disposal().writer,
        Some(HandleCloseOutcome::Interrupted)
    );
    lease.dispose();
    lease.dispose();
    assert_eq!(
        lease.disposal().writer,
        Some(HandleCloseOutcome::Interrupted)
    );
    assert_eq!(raw(&lease.reader().ends.writer), Some(writer));
    assert_eq!(test_seams::close_attempts(), 2);
    // Only this test knows the fault was before the native call.
    checked(unsafe { CloseHandle(writer) }).unwrap();
    lease
        .reader()
        .ends
        .writer
        .as_mut()
        .unwrap()
        .forget_without_close();
    assert!(!lease.residual());
}

fn limit() -> Instant {
    Instant::now() + Duration::from_secs(2)
}

fn write(lease: &mut ReaderLease, data: &[u8]) {
    write_to(raw(&lease.reader().ends.writer).unwrap(), data);
}

pub(in crate::exec::windows) fn write_to(writer: HANDLE, data: &[u8]) {
    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    let mut n = 0;
    checked(unsafe {
        WriteFile(
            writer,
            data.as_ptr(),
            data.len() as u32,
            &mut n,
            ptr::null_mut(),
        )
    })
    .unwrap();
    assert_eq!(n as usize, data.len());
}

fn pending(lease: &mut ReaderLease) {
    lease.reader().issue();
    assert_eq!(lease.reader().phase, Phase::Pending);
    assert_eq!(
        unsafe { WaitForSingleObject(lease.pending_event().unwrap(), 0) },
        WAIT_TIMEOUT
    );
    lease.reader().observe();
    assert_eq!(lease.reader().phase, Phase::Pending);
    assert_eq!(lease.evidence(), Evidence::default());
}

fn completed_event(lease: &ReaderLease) {
    assert_eq!(
        unsafe { WaitForSingleObject(lease.pending_event().unwrap(), 2000) },
        WAIT_OBJECT_0
    );
}

fn finish(lease: &mut ReaderLease) {
    assert!(lease.io_settled());
    lease.dispose();
    assert!(!lease.residual());
}

#[test]
fn native_listed_synchronous_writer_and_buffered_broken_pipe() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    let event = raw(&lease.reader().ends.event).unwrap();
    super::super::tests::run_pipe_writer(&mut lease, event);
    assert_eq!(unsafe { WaitForSingleObject(event, 0) }, WAIT_TIMEOUT);
    lease.reader().issue();
    assert_eq!(lease.reader().phase, Phase::Synchronous);
    let mut data = Vec::new();
    let report = lease.final_drain(limit(), |chunk| data.extend_from_slice(chunk));
    assert_eq!(report.stop, Some(Stop::Eof));
    assert!(!report.unobserved_remaining_possible());
    assert_eq!(report.handed_to_consumer, data.len());
    assert_eq!(
        String::from_utf8(data).unwrap().lines().collect::<Vec<_>>(),
        [
            "EOF_OK",
            "ENV_OK",
            "PATH_ABSENT",
            "STDOUT_OK",
            "EVENT_NOT_INHERITED",
            "STDERR_OK"
        ]
    );
    assert_eq!(lease.final_drain(limit(), |_| panic!("replayed")), report);
    finish(&mut lease);
}

#[test]
fn native_pending_success_exactly_once_and_event_reuse() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    let mut data = Vec::new();
    let original = addresses(&mut lease);
    pending(&mut lease);
    write(&mut lease, b"one");
    completed_event(&lease);
    assert_eq!(
        lease.turn(limit(), || false, |b| data.extend_from_slice(b)),
        Turn::Pending
    );
    assert_eq!(data, b"one");
    assert_eq!(
        unsafe { WaitForSingleObject(lease.pending_event().unwrap(), 0) },
        WAIT_TIMEOUT
    );
    assert_eq!(addresses(&mut lease), original);
    write(&mut lease, b"two");
    lease.take_writer().unwrap().close().unwrap();
    let report = lease.final_drain(limit(), |b| data.extend_from_slice(b));
    assert_eq!(data, b"onetwo");
    assert_eq!(report.handed_to_consumer, 3);
    assert_eq!(report.stop, Some(Stop::Eof));
    finish(&mut lease);
}

#[test]
fn native_cancel_after_success_not_found_observes_late_bytes_once() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    pending(&mut lease);
    write(&mut lease, b"late");
    completed_event(&lease);
    assert!(lease.cancel_and_reap(limit()));
    let evidence = lease.evidence();
    assert_eq!(evidence.cancellation, Some(Cancellation::NotFound));
    assert_eq!(evidence.discarded_observed, 4);
    assert_eq!(evidence.stop, Some(Stop::Cancelled));
    assert!(evidence.unobserved_remaining_possible());
    assert!(lease.cancel_and_reap(limit()));
    assert_eq!(
        lease.final_drain(limit(), |_| panic!("late callback")),
        evidence
    );
    finish(&mut lease);
}

#[test]
fn native_cross_thread_cancel_after_issuer_exit() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    let original = addresses(&mut lease);
    std::thread::scope(|scope| {
        scope.spawn(|| pending(&mut lease)).join().unwrap();
    });
    assert_eq!(addresses(&mut lease), original);
    // On this host issuer exit itself completes the pending I/O. Observe
    // readiness first so the subsequent cancellation is provably late.
    completed_event(&lease);
    lease.reader().cancel();
    assert_eq!(lease.evidence().cancellation, Some(Cancellation::NotFound));
    assert!(!lease.io_settled());
    assert!(lease.cancel_and_reap(limit()));
    assert!(lease.evidence().aborted);
    assert!(lease.evidence().capture_failed);
    assert_eq!(lease.take_diagnostic(), Some(ERROR_OPERATION_ABORTED));
    finish(&mut lease);
}

#[test]
fn native_cross_thread_cancels_live_outstanding_operation() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    let original = addresses(&mut lease);
    pending(&mut lease);
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                assert_eq!(addresses(&mut lease), original);
                lease.reader().cancel();
            })
            .join()
            .unwrap();
    });
    assert_eq!(lease.evidence().cancellation, Some(Cancellation::Requested));
    assert!(!lease.io_settled());
    completed_event(&lease);
    lease.reader().observe();
    assert_eq!(
        lease.reader().phase,
        Phase::Completed(Err(ERROR_OPERATION_ABORTED))
    );
    assert!(lease.cancel_and_reap(limit()));
    assert!(lease.evidence().aborted);
    assert!(!lease.evidence().capture_failed);
    assert!(lease.evidence().unobserved_remaining_possible());
    finish(&mut lease);
}

#[test]
fn native_silent_writer_drain_deadline_then_aborted_completion() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    let writer = lease.take_writer().unwrap();
    let start = Instant::now();
    let report = lease.final_drain(limit(), |_| panic!("silent"));
    let drained = start.elapsed();
    assert!(drained >= DRAIN_BOUND && drained < DRAIN_BOUND + Duration::from_secs(1));
    assert_eq!(report.stop, Some(Stop::Deadline));
    assert!(!lease.io_settled());
    assert!(lease.cancel_and_reap(limit()));
    assert_eq!(lease.evidence().cancellation, Some(Cancellation::Requested));
    assert!(lease.evidence().aborted);
    assert_eq!(lease.evidence().stop, Some(Stop::Deadline));
    assert!(lease.evidence().unobserved_remaining_possible());
    finish(&mut lease);
    writer.close().unwrap();
}

#[test]
fn native_late_broken_pipe_does_not_erase_outer_deadline() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    let start = Instant::now();
    let cutoff = start + Duration::from_millis(25);
    let report = lease.final_drain(cutoff, |_| panic!("silent"));
    assert!(Instant::now() >= cutoff);
    assert_eq!(report.stop, Some(Stop::Deadline));
    lease.take_writer().unwrap().close().unwrap();
    completed_event(&lease);
    assert!(lease.cancel_and_reap(limit()));
    assert!(lease.evidence().eof_reached);
    assert_eq!(lease.evidence().stop, Some(Stop::Deadline));
    assert!(lease.evidence().unobserved_remaining_possible());
    finish(&mut lease);
}

fn inject(lease: &mut ReaderLease, count: usize, result: Result<usize, u32>) {
    assert!(lease.io_settled());
    let faults = &mut lease.reader().faults;
    faults.completions = count;
    faults.result = Some(result);
}

#[test]
fn injected_zero_success_spends_credit_then_native_data() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    write(&mut lease, b"still here");
    lease.take_writer().unwrap().close().unwrap();
    inject(&mut lease, 16, Ok(0));
    assert_eq!(
        lease.turn(limit(), || false, |_| panic!("zero callback")),
        Turn::Yield
    );
    assert_eq!(lease.reader().faults.completions, 0);
    assert_eq!(lease.evidence(), Evidence::default());
    let mut data = Vec::new();
    let report = lease.final_drain(limit(), |b| data.extend_from_slice(b));
    assert_eq!(data, b"still here");
    assert_eq!(report.stop, Some(Stop::Eof));
    finish(&mut lease);
}

#[test]
fn injected_no_data_unexpected_abort_and_other_read_failure_are_sticky() {
    let _fixture = fixture_guard();
    for code in [ERROR_NO_DATA, ERROR_OPERATION_ABORTED, ERROR_ACCESS_DENIED] {
        let mut lease = pair();
        inject(&mut lease, 1, Err(code));
        assert_eq!(
            lease.turn(limit(), || false, |_| unreachable!()),
            Turn::Stopped
        );
        assert_eq!(lease.take_diagnostic(), Some(code));
        assert_eq!(lease.take_diagnostic(), None);
        lease.take_writer().unwrap().close().unwrap();
        let report = lease.final_drain(limit(), |_| unreachable!());
        assert!(report.capture_failed);
        assert!(!report.eof_reached);
        assert_eq!(report.stop, Some(Stop::ReadError));
        assert!(report.unobserved_remaining_possible());
        finish(&mut lease);
    }
}

#[test]
fn native_flood_checks_control_and_caps_exact_and_partial_reads() {
    let _fixture = fixture_guard();
    for excess in [0, 1] {
        let mut lease = pair();
        let writer = lease.take_writer().unwrap();
        let handle = writer.raw().unwrap();
        // Refill only an empty pipe, with at most its inbound quota.
        let block = [42u8; 8192];
        write_to(handle, &block);
        let mut checks = 0;
        let active = std::cell::Cell::new(0);
        let refill = |b: &[u8]| {
            assert_eq!(b, block);
            active.set(active.get() + b.len());
            if active.get() < 19 * 8192 {
                write_to(handle, &block);
            }
        };
        assert_eq!(
            lease.turn(
                limit(),
                || {
                    checks += 1;
                    checks == 4
                },
                refill
            ),
            Turn::Yield
        );
        assert_eq!(active.get(), 3 * 8192);
        assert_eq!(lease.turn(limit(), || false, refill), Turn::Yield);
        assert_eq!(active.get(), 19 * 8192);

        // Prefix the cap+1 case with one byte so the final full chunk
        // must be split at the delivery boundary.
        let mut delivered = 0;
        write_to(handle, if excess == 1 { &block[..1] } else { &block });
        let report = lease.final_drain(limit(), |b| {
            delivered += b.len();
            if delivered < 1 << 20 {
                write_to(handle, &block);
            }
        });
        writer.close().unwrap();
        assert_eq!(report.stop, Some(Stop::Cap));
        assert_eq!(delivered, 1 << 20);
        assert_eq!(report.handed_to_consumer, delivered);
        assert_eq!(report.discarded_observed, excess);
        assert!(report.unobserved_remaining_possible());
        assert_eq!(lease.final_drain(limit(), |_| panic!("restarted")), report);
        finish(&mut lease);
    }
}

#[test]
fn injected_cancel_failure_withheld_through_budget_deposit_then_native_recovery() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    let original = addresses(&mut lease);
    pending(&mut lease);
    let event = lease.pending_event().unwrap();
    let server = raw(&lease.reader().ends.server);
    lease.reader().faults.cancel_result = Some(Cancellation::Failed(ERROR_ACCESS_DENIED));
    lease.reader().faults.hide_result = true;
    test_seams::reset_close_attempts();
    let start = Instant::now();
    assert!(!lease.cancel_and_reap(limit()));
    assert!(start.elapsed() >= REAP_BOUND && start.elapsed() < REAP_BOUND + Duration::from_secs(1));
    assert_eq!(
        lease.evidence().cancellation,
        Some(Cancellation::Failed(ERROR_ACCESS_DENIED))
    );
    lease.dispose();
    assert_eq!(lease.disposal(), Disposal::default());
    assert_eq!(test_seams::close_attempts(), 0);
    assert!(lease.residual());
    assert_eq!(
        lease.turn(limit(), || false, |_| unreachable!()),
        Turn::Stopped
    );
    let (registry, pre) = register_reader(&mut lease);
    let id = pre.custody_id();
    drop(lease);
    let mut lease = registry
        .registry
        .take_quarantined_fixture(id)
        .unwrap()
        .reader
        .unwrap();
    assert_eq!(addresses(&mut lease), original);
    assert_eq!(lease.pending_event(), Some(event));
    assert_eq!(raw(&lease.reader().ends.server), server);
    assert_eq!(unsafe { WaitForSingleObject(event, 0) }, WAIT_TIMEOUT);
    write(&mut lease, b"late data");
    completed_event(&lease);
    lease.reader().faults = Faults::default();
    assert!(lease.cancel_and_reap(limit()));
    assert_eq!(lease.evidence().discarded_observed, 9);
    assert!(lease.cancel_and_reap(limit()));
    assert_eq!(lease.evidence().discarded_observed, 9);
    finish(&mut lease);
    lease.dispose();
    assert_eq!(test_seams::close_attempts(), 3);
}

#[test]
fn injected_hidden_abort_after_native_cancel_preserves_accepted_cancellation() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    pending(&mut lease);
    lease.reader().faults.hide_result = true;
    let until = Instant::now() + Duration::from_millis(25);
    assert!(!lease.cancel_and_reap(until));
    assert!(Instant::now() >= until);
    assert_eq!(lease.evidence().cancellation, Some(Cancellation::Requested));
    completed_event(&lease);
    lease.dispose();
    assert!(lease.residual());
    lease.reader().faults.hide_result = false;
    assert!(lease.cancel_and_reap(limit()));
    assert_eq!(lease.evidence().cancellation, Some(Cancellation::NotFound));
    assert!(lease.evidence().aborted);
    assert!(!lease.evidence().capture_failed);
    finish(&mut lease);
}

#[test]
fn injected_inconclusive_observation_and_failed_wait_retain_native_pending_read() {
    let _fixture = fixture_guard();
    for query in [true, false] {
        let mut lease = pair();
        pending(&mut lease);
        let original = addresses(&mut lease);
        if query {
            lease.reader().faults.query_error = Some(ERROR_INVALID_HANDLE);
        } else {
            lease.reader().faults.wait_error = Some(ERROR_INVALID_HANDLE);
        }
        let report = lease.final_drain(limit(), |_| unreachable!());
        assert_eq!(report.stop, Some(Stop::ReadError));
        assert_eq!(lease.take_diagnostic(), Some(ERROR_INVALID_HANDLE));
        assert!(lease.evidence().capture_failed);
        assert!(!lease.io_settled());
        lease.dispose();
        assert_eq!(lease.disposal(), Disposal::default());
        assert_eq!(addresses(&mut lease), original);
        lease.take_writer().unwrap().close().unwrap();
        completed_event(&lease);
        assert!(lease.cancel_and_reap(limit()));
        let report = lease.evidence();
        assert!(report.eof_reached && report.capture_failed);
        assert_eq!(report.stop, Some(Stop::ReadError));
        assert!(report.unobserved_remaining_possible());
        finish(&mut lease);
    }
}

#[test]
fn native_consumer_unwind_retires_before_callback_and_preserves_payload() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    write(&mut lease, b"first");
    let mut calls = 0;
    let panic = catch_unwind(AssertUnwindSafe(|| {
        lease.final_drain(limit(), |bytes| {
            calls += 1;
            assert_eq!(bytes, b"first");
            std::panic::panic_any(1234u32);
        });
    }))
    .unwrap_err();
    assert_eq!(panic.downcast_ref::<u32>(), Some(&1234));
    assert!(lease.io_settled());
    assert_eq!(lease.evidence().handed_to_consumer, 5);
    assert_eq!(lease.evidence().discarded_observed, 0);
    assert!(lease.evidence().capture_failed);
    write(&mut lease, b"second");
    assert_eq!(
        lease.final_drain(limit(), |_| calls += 1).stop,
        Some(Stop::ReadError)
    );
    assert_eq!(calls, 1);
    finish(&mut lease);
}

#[test]
fn injected_unwind_surrounding_native_issue_and_observation() {
    let _fixture = fixture_guard();
    for at in [
        "before issue",
        "after issue",
        "before observation",
        "after observation",
    ] {
        let mut lease = pair();
        let original = addresses(&mut lease);
        if at.contains("observation") {
            pending(&mut lease);
            write(&mut lease, b"observed");
            completed_event(&lease);
        }
        lease.reader().faults.panic_at = Some(at);
        let panic = catch_unwind(AssertUnwindSafe(|| {
            lease.turn(limit(), || false, |_| panic!("consumer"));
        }))
        .unwrap_err();
        assert_eq!(panic.downcast_ref::<&str>(), Some(&at));
        assert_eq!(addresses(&mut lease), original);
        assert!(lease.evidence().capture_failed);
        assert_eq!(
            lease.evidence().discarded_observed,
            if at.contains("observation") { 8 } else { 0 }
        );
        assert_eq!(lease.evidence().aborted, at == "after issue");
        finish(&mut lease);
    }
}

#[test]
fn injected_emergency_panic_preserves_original_and_pending_owner() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    lease.reader().faults.panic_at = Some("after issue");
    lease.reader().faults.panic_cancel = true;
    let panic = catch_unwind(AssertUnwindSafe(|| {
        lease.turn(limit(), || false, |_| unreachable!());
    }))
    .unwrap_err();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"after issue"));
    assert_eq!(
        lease
            .reader()
            .secondary_panic
            .take()
            .unwrap()
            .downcast_ref::<&str>(),
        Some(&"secondary cancel panic")
    );
    assert!(!lease.io_settled());
    lease.dispose();
    assert_eq!(lease.disposal(), Disposal::default());
    assert!(lease.cancel_and_reap(limit()));
    assert!(lease.evidence().aborted);
    finish(&mut lease);
}

#[test]
fn injected_accepted_cancel_racing_native_success_discards_once() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    pending(&mut lease);
    lease.reader().faults.cancel_result = Some(Cancellation::Requested);
    lease.reader().cancel();
    assert!(!lease.io_settled());
    write(&mut lease, b"race");
    completed_event(&lease);
    assert!(lease.cancel_and_reap(limit()));
    assert_eq!(lease.evidence().discarded_observed, 4);
    assert!(!lease.evidence().aborted);
    assert_eq!(lease.evidence().stop, Some(Stop::Cancelled));
    assert!(lease.cancel_and_reap(limit()));
    assert_eq!(lease.evidence().discarded_observed, 4);
    finish(&mut lease);
}

#[test]
fn injected_uncertain_issue_never_reuses_or_closes() {
    let _fixture = fixture_guard();
    let mut lease = pair();
    let original = addresses(&mut lease);
    lease.reader().phase = Phase::Issuing;
    test_seams::reset_close_attempts();
    assert_eq!(
        lease.turn(limit(), || false, |_| unreachable!()),
        Turn::Stopped
    );
    lease.reader().issue();
    assert!(!lease.cancel_and_reap(limit()));
    lease.dispose();
    assert_eq!(test_seams::close_attempts(), 0);
    assert_eq!(lease.reader().phase, Phase::Issuing);
    assert_eq!(addresses(&mut lease), original);
    // Only the seam knows no native call took place.
    lease.reader().phase = Phase::Idle;
    finish(&mut lease);
}

#[test]
fn native_completion_retired_after_cutoff_records_original_stop() {
    let _fixture = fixture_guard();
    for bytes in [false, true] {
        let mut lease = pair();
        pending(&mut lease);
        if bytes {
            write(&mut lease, b"past");
        }
        lease.take_writer().unwrap().close().unwrap();
        completed_event(&lease);
        lease.reader().observe();
        lease
            .reader()
            .retire(Instant::now(), &mut |_| panic!("past cutoff"));
        assert_eq!(lease.evidence().stop, Some(Stop::Deadline));
        assert_eq!(lease.evidence().eof_reached, !bytes);
        assert_eq!(
            lease.evidence().discarded_observed,
            if bytes { 4 } else { 0 }
        );
        assert!(lease.evidence().unobserved_remaining_possible());
        finish(&mut lease);
    }
}

#[test]
fn native_restricting_sid_outside_logon_is_denied_writer() {
    use windows_sys::Win32::Security::{
        CreateRestrictedToken, CreateWellKnownSid, ImpersonateLoggedOnUser, IsTokenRestricted,
        RevertToSelf, WinBuiltinGuestsSid, DISABLE_MAX_PRIVILEGE, SID_AND_ATTRIBUTES,
        TOKEN_DUPLICATE, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let _fixture = fixture_guard();
    let name = pipe_name().unwrap();
    let mut lease = ReaderLease::new();
    create_server(&mut lease.reader().ends.server, &name).unwrap();
    let mut token = ptr::null_mut();
    let mut restricted = ptr::null_mut();
    let mut sid = [0u32; 32];
    let mut size = size_of_val(&sid) as u32;
    let guest = SID_AND_ATTRIBUTES {
        Sid: sid.as_mut_ptr().cast(),
        Attributes: 0,
    };
    unsafe {
        checked(CreateWellKnownSid(
            WinBuiltinGuestsSid,
            ptr::null_mut(),
            guest.Sid,
            &mut size,
        ))
        .unwrap();
        checked(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_QUERY,
            &mut token,
        ))
        .unwrap();
        checked(CreateRestrictedToken(
            token,
            DISABLE_MAX_PRIVILEGE,
            0,
            ptr::null(),
            0,
            ptr::null(),
            1,
            &guest,
            &mut restricted,
        ))
        .unwrap();
        checked(CloseHandle(token)).unwrap();
        assert_ne!(IsTokenRestricted(restricted), 0);
        checked(ImpersonateLoggedOnUser(restricted)).unwrap();
        let result = catch_unwind(AssertUnwindSafe(|| {
            open_writer(&mut lease.reader().ends.writer, &name)
        }));
        checked(RevertToSelf()).unwrap();
        checked(CloseHandle(restricted)).unwrap();
        assert_eq!(
            result.unwrap(),
            Err(SetupError::Native(ERROR_ACCESS_DENIED))
        );
    }
    open_writer(&mut lease.reader().ends.writer, &name).unwrap();
    finish(&mut lease);
}

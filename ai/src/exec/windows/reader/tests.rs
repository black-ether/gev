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
    let panic = catch_unwind(AssertUnwindSafe(move || {
        let _owner = lease;
        panic!("caller lost");
    }))
    .unwrap_err();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"caller lost"));
    let mut recovered = ReaderLease::recover_deposit().unwrap();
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

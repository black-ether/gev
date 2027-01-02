use super::*;
use crate::temp::TestDir;

fn create(dir: &TestDir, path: &str, bytes: &[u8]) -> Result<PathBuf, WriteFailure> {
    CreateTarget::open(path, Some(dir.path()))?.commit(bytes)
}

fn assert_no_stage(dir: &Path) {
    assert!(
        fs::read_dir(dir).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".gev-edit-")
        }),
        "owned stage left in {dir:?}"
    );
}

fn finalize(stage: &mut Stage, bytes: &[u8], permissions: Option<Permissions>) -> io::Result<()> {
    stage.finalize(bytes, permissions, |file, bytes| file.write_all(bytes))
}

#[test]
fn publishes_exact_utf8_and_accepts_empty_content() {
    let dir = TestDir::new("create-bytes");
    fs::create_dir(dir.join("existing")).unwrap();
    for (path, bytes) in [
        ("empty.txt", ""),
        ("existing/注記.txt", "\u{feff}hello λ\r\nlast"),
        ("lf.txt", "\nlast\n"),
    ] {
        let written = create(&dir, path, bytes.as_bytes()).unwrap();
        assert_eq!(fs::read(written).unwrap(), bytes.as_bytes());
    }
    assert_no_stage(dir.path());
    assert_no_stage(&dir.join("existing"));
}

#[test]
fn rejects_invalid_leaves_and_requires_an_existing_directory() {
    let dir = TestDir::new("create-path");
    fs::write(dir.join("file"), b"existing").unwrap();
    for path in ["", ".", "..", "dir/", "dir/.", "dir/..", "bad\0name"] {
        assert_eq!(
            create(&dir, path, b"new").unwrap_err().reason,
            "invalid_path",
            "{path:?}"
        );
    }
    #[cfg(windows)]
    for path in [
        "bad\\",
        "trailing. ",
        "thing:alternate",
        "CON.txt",
        "LPT².txt",
        "name?",
    ] {
        assert_eq!(
            create(&dir, path, b"new").unwrap_err().reason,
            "invalid_path",
            "{path:?}"
        );
    }
    assert_eq!(
        create(&dir, "missing/child", b"new").unwrap_err().reason,
        "missing_parent"
    );
    assert_eq!(
        create(&dir, "file/child", b"new").unwrap_err().reason,
        "invalid_parent"
    );
    assert!(!dir.join("missing").exists());
    assert_eq!(fs::read(dir.join("file")).unwrap(), b"existing");
    assert_no_stage(dir.path());
}

#[test]
fn preserves_existing_entries_and_competitors_that_arrive_after_staging() {
    let dir = TestDir::new("create-collision");
    let file = dir.join("original");
    fs::write(&file, b"original").unwrap();
    let make_entry = |kind, destination: &Path| -> io::Result<()> {
        match kind {
            "file" => fs::write(destination, b"winner"),
            "dir" => fs::create_dir(destination),
            "hardlink" => fs::hard_link(&file, destination),
            "link" | "dangling" => {
                let referent = if kind == "link" {
                    file.clone()
                } else {
                    dir.join("absent")
                };
                #[cfg(unix)]
                return std::os::unix::fs::symlink(referent, destination);
                #[cfg(windows)]
                return std::os::windows::fs::symlink_file(referent, destination);
                #[cfg(not(any(unix, windows)))]
                Err(io::ErrorKind::Unsupported.into())
            }
            _ => unreachable!(),
        }
    };
    let verify = |kind, path: &Path| match kind {
        "file" => assert_eq!(fs::read(path).unwrap(), b"winner"),
        "dir" => assert!(path.is_dir()),
        "hardlink" => assert_eq!(fs::read(path).unwrap(), b"original"),
        "link" => assert_eq!(fs::read_link(path).unwrap(), file),
        "dangling" => assert_eq!(fs::read_link(path).unwrap(), dir.join("absent")),
        _ => unreachable!(),
    };
    for kind in ["file", "dir", "hardlink", "link", "dangling"] {
        let existing = format!("existing-{kind}");
        if let Err(error) = make_entry(kind, &dir.join(&existing)) {
            #[cfg(windows)]
            if matches!(kind, "link" | "dangling") && error.raw_os_error() == Some(1314) {
                eprintln!("Windows did not grant symlink creation privilege for {kind} fixture");
                continue;
            }
            panic!("{kind}: {error}");
        }
        let error = create(&dir, &existing, b"new").unwrap_err();
        assert_eq!(
            (error.phase, error.reason),
            (Phase::Validate, "destination_exists"),
            "{kind}"
        );
        verify(kind, &dir.join(&existing));

        let racing = format!("racing-{kind}");
        let target = CreateTarget::open(&racing, Some(dir.path())).unwrap();
        let error = target
            .commit_with(b"new", finalize, |_| {
                make_entry(kind, &dir.join(&racing)).unwrap();
            })
            .unwrap_err();
        assert_eq!(
            (error.phase, error.reason),
            (Phase::Publish, "destination_exists"),
            "{kind}: {error:?}"
        );
        assert!(!error.cleanup_failed);
        verify(kind, &dir.join(&racing));
    }
    assert_eq!(fs::read(file).unwrap(), b"original");
    assert!(!dir.join("absent").exists());
    assert_no_stage(dir.path());
}

#[test]
fn independent_creators_publish_one_complete_file() {
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = TestDir::new("creators");
    let first = CreateTarget::open("one.txt", Some(dir.path())).unwrap();
    let second = CreateTarget::open("one.txt", Some(dir.path())).unwrap();
    let first_bytes = "first".repeat(64 * 1024);
    let second_bytes = "second".repeat(64 * 1024);
    std::thread::scope(|scope| {
        let (staged, ready) = mpsc::channel();
        let start = |target: CreateTarget, bytes: Vec<u8>| {
            let (proceed, wait) = mpsc::channel();
            let staged = staged.clone();
            let thread = scope.spawn(move || {
                target.commit_with(&bytes, finalize, |_| {
                    staged.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(10)).unwrap();
                })
            });
            (proceed, thread)
        };
        let (release_first, first) = start(first, first_bytes.as_bytes().to_vec());
        let (release_second, second) = start(second, second_bytes.as_bytes().to_vec());
        drop(staged);
        for _ in 0..2 {
            ready.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        assert!(!dir.join("one.txt").exists());
        release_first.send(()).unwrap();
        release_second.send(()).unwrap();
        let (winner, loser) = match (first.join().unwrap(), second.join().unwrap()) {
            (Ok(_), Err(loser)) => (&first_bytes, loser),
            (Err(loser), Ok(_)) => (&second_bytes, loser),
            result => panic!("expected one successful publication: {result:?}"),
        };
        assert_eq!(
            (loser.phase, loser.reason),
            (Phase::Publish, "destination_exists")
        );
        assert_eq!(fs::read(dir.join("one.txt")).unwrap(), winner.as_bytes());
    });
    assert_no_stage(dir.path());
}

#[test]
fn staging_write_failure_cleans_the_stage_and_leaves_no_destination() {
    let dir = TestDir::new("create-write-fail");
    let target = CreateTarget::open("new", Some(dir.path())).unwrap();
    let error = target
        .commit_with(
            b"full content",
            |stage, _, _| {
                stage.file.write_all(b"partial")?;
                Err(io::Error::other("injected write failure"))
            },
            |_| panic!("staging failed"),
        )
        .unwrap_err();
    assert_eq!((error.phase, error.reason), (Phase::Stage, "io"));
    assert!(!dir.join("new").exists());
    assert_no_stage(dir.path());
}

#[cfg(unix)]
#[test]
fn rechecking_the_parent_prevents_redirected_publication_and_cleans_the_original_stage() {
    let dir = TestDir::new("create-rebind");
    fs::create_dir(dir.join("parent")).unwrap();
    let target = CreateTarget::open("parent/new", Some(dir.path())).unwrap();
    let error = target
        .commit_with(b"new", finalize, |_| {
            fs::rename(dir.join("parent"), dir.join("old-parent")).unwrap();
            fs::create_dir(dir.join("parent")).unwrap();
        })
        .unwrap_err();
    assert_eq!(
        (error.phase, error.reason),
        (Phase::Recheck, "snapshot_changed")
    );
    for parent in ["parent", "old-parent"] {
        assert_eq!(fs::read_dir(dir.join(parent)).unwrap().count(), 0);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn rejects_a_filesystem_outside_the_no_replace_allowlist() {
    let leaf = format!("/proc/gev-create-{}", crate::temp::unique_suffix());
    let error = CreateTarget::open(&leaf, None).err().unwrap();
    assert_eq!(
        (error.phase, error.reason),
        (Phase::Validate, "unsupported_publication")
    );
}

#[cfg(unix)]
#[test]
fn strict_and_normal_umask_are_verified_in_isolated_children() {
    use std::process::Command;

    for umask in ["022", "077"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "edit::target::create::tests::creation_mode_child",
                "--nocapture",
            ])
            .env("GEV_CREATE_TEST_UMASK", umask)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(unix)]
#[test]
fn creation_mode_child() {
    use std::os::unix::fs::PermissionsExt as _;

    let Ok(value) = std::env::var("GEV_CREATE_TEST_UMASK") else {
        return;
    };
    let mask = libc::mode_t::from_str_radix(&value, 8).unwrap();
    // This test is invoked alone in a child process. Production creation
    // does not read or change the umask through this syscall.
    unsafe { libc::umask(mask) };
    let dir = TestDir::new("create-mode");
    let target = CreateTarget::open("new", Some(dir.path())).unwrap();
    let expected = 0o666 & !(mask as u32);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    target
        .commit_with(b"content", finalize, |stage| {
            assert_eq!(mode(stage), expected);
        })
        .unwrap();
    assert_eq!(mode(&dir.join("new")), expected);

    let target = CreateTarget::open("mode-failed", Some(dir.path())).unwrap();
    let error = target
        .commit_with(
            b"bytes",
            |stage, bytes, permissions| {
                assert_eq!(permissions.unwrap().mode() & 0o7777, expected);
                stage.file.write_all(bytes)?;
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected final mode failure",
                ))
            },
            |_| panic!("final permissions were not applied"),
        )
        .unwrap_err();
    assert_eq!(
        (error.phase, error.reason),
        (Phase::Stage, "permission_denied")
    );
    assert!(!dir.join("mode-failed").exists());

    let old = dir.join("replace");
    fs::write(&old, b"old").unwrap();
    fs::set_permissions(&old, Permissions::from_mode(0o751)).unwrap();
    Snapshot::read("replace", Some(dir.path()))
        .unwrap()
        .commit(b"new", None, |file, bytes| file.write_all(bytes), || {})
        .unwrap();
    assert_eq!(mode(&old), 0o751);
    assert_no_stage(dir.path());
}

#[cfg(windows)]
#[test]
fn windows_renames_unicode_beyond_max_path_and_preserves_native_acl_inheritance() {
    use std::os::windows::ffi::OsStrExt as _;
    use std::slice;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{ACL, DACL_SECURITY_INFORMATION};

    fn dacl(path: &Path) -> Vec<u8> {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut acl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: the output pointers and NUL-terminated path are live.
        unsafe {
            let code = GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut acl,
                std::ptr::null_mut(),
                &mut descriptor,
            );
            assert_eq!(code, 0);
            assert!(!acl.is_null());
            let bytes = slice::from_raw_parts(acl.cast(), (*acl).AclSize as usize).to_vec();
            LocalFree(descriptor);
            bytes
        }
    }

    let dir = TestDir::new("create-long-path");
    let parent = vec!["long_component".repeat(6); 4].join("/");
    fs::create_dir_all(dir.join(&parent)).unwrap();
    let parent = fs::canonicalize(dir.join(&parent)).unwrap();
    let reference = parent.join("reference.txt");
    fs::write(&reference, b"ordinary creation").unwrap();
    let path = parent.join("新規.txt");
    let path_string = path.to_str().unwrap();
    assert!(path_string.encode_utf16().count() > 260);
    create(&dir, path_string, b"exact bytes").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"exact bytes");
    assert_eq!(dacl(&path), dacl(&reference));
    assert_no_stage(&parent);
}

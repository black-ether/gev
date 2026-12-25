//! Sweep of abandoned private staging directories.
//!
//! Every `Staging` directory is cleaned up by `Drop` — which a killed
//! process never runs. Before this sweep, a SIGKILL mid-transaction
//! stranded its staging in the installation or registry root forever
//! (Hana's A9.4 D3: a `.publish-image-<pid>-<nonce>` directory holding a
//! full core copy survived both recovery and a later rollback), and
//! repeated interruptions accumulated without bound.
//!
//! A sweep runs only while the caller holds the lock that serialises
//! the root it sweeps — the installation lock for the bin root, plus
//! the registry lock for the registry — so no live transaction can be
//! staging there concurrently. Even under the lock, a directory is
//! removed only when its name matches the exact private-staging shape
//! for a known operation of that root, it is a real directory (never a
//! link), and the process id embedded in its name is not this process
//! and is *provably* no longer alive. Liveness fails closed (Hana's
//! A9.4 source audit): a pid outside the valid process-id range is
//! never classified at all — the name did not come from a real
//! transaction — and any liveness query whose answer is uncertain
//! leaves the directory in place. Journals, transaction workspaces,
//! retained backups, retired images and anything else — including
//! names that merely resemble staging — are never touched. A removal
//! that fails (a locked file on Windows) is left for the next sweep,
//! not treated as an error.

use crate::extensions::checked_metadata;
use std::fs;
use std::path::Path;

/// Staging operations rooted in the installation directory.
const INSTALL_OPERATIONS: &[&str] = &[
    "update",
    "prepare-transaction",
    "prepare-recovery",
    "publish-image",
];

/// Staging operations rooted in the extension registry.
const REGISTRY_OPERATIONS: &[&str] = &[
    "prepare-editor",
    "publish-editor",
    "install",
    "remove",
    "registry-claim",
];

pub(in crate::update) fn sweep_install(root: &Path) -> usize {
    sweep_staging(root, INSTALL_OPERATIONS)
}

pub(in crate::update) fn sweep_registry(registry: &Path) -> usize {
    sweep_staging(registry, REGISTRY_OPERATIONS)
}

fn sweep_staging(root: &Path, operations: &[&str]) -> usize {
    let mut removed = 0;
    let Ok(entries) = fs::read_dir(root) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| staging_pid(name, operations))
        else {
            continue;
        };
        if pid == std::process::id() || liveness(pid) != Liveness::Dead {
            continue;
        }
        let path = entry.path();
        if checked_metadata(&path, true).is_err() {
            continue;
        }
        if fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// The owning pid of a `.{operation}-{pid}-{nonce}` staging directory,
/// or `None` for any other name. Operations contain hyphens, so the two
/// numeric fields are split from the right.
fn staging_pid(name: &str, operations: &[&str]) -> Option<u32> {
    let name = name.strip_prefix('.')?;
    let (rest, nonce) = name.rsplit_once('-')?;
    let (operation, pid) = rest.rsplit_once('-')?;
    if !operations.contains(&operation)
        || nonce.is_empty()
        || !nonce.bytes().all(|byte| byte.is_ascii_digit())
        || pid.is_empty()
        || !pid.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    // A real staging pid comes from a live process at creation time, so
    // it is always within the platform's process-id range (a signed
    // 32-bit pid on both Unix and Windows). Zero and out-of-range
    // values are never classified: the name is not transaction
    // staging, whatever it resembles.
    pid.parse()
        .ok()
        .filter(|pid| *pid != 0 && *pid <= i32::MAX as u32)
}

/// Whether the process that owned a staging directory is gone. Only
/// `Dead` authorises removal; `Unknown` fails closed and keeps the
/// directory for a later sweep.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Liveness {
    Alive,
    Dead,
    Unknown,
}

#[cfg(unix)]
fn liveness(pid: u32) -> Liveness {
    if unsafe { libc::kill(pid as libc::pid_t, 0) } == 0 {
        return Liveness::Alive;
    }
    match std::io::Error::last_os_error().raw_os_error() {
        // Exists but owned by someone else.
        Some(code) if code == libc::EPERM => Liveness::Alive,
        // No such process: the only certain-death answer.
        Some(code) if code == libc::ESRCH => Liveness::Dead,
        _ => Liveness::Unknown,
    }
}

#[cfg(windows)]
fn liveness(pid: u32) -> Liveness {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    const STILL_ACTIVE: u32 = 259;
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return match unsafe { GetLastError() } {
            // A process we may not inspect still exists.
            ERROR_ACCESS_DENIED => Liveness::Alive,
            // No process carries this (in-range) pid.
            ERROR_INVALID_PARAMETER => Liveness::Dead,
            _ => Liveness::Unknown,
        };
    }
    let mut code = 0;
    let result = if unsafe { GetExitCodeProcess(handle, &mut code) } == 0 {
        // The one query that could prove death failed: fail closed.
        Liveness::Unknown
    } else if code == STILL_ACTIVE {
        Liveness::Alive
    } else {
        Liveness::Dead
    };
    unsafe { CloseHandle(handle) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::Staging;
    use std::path::PathBuf;
    use std::process::{Child, Command};
    use std::thread;
    use std::time::Duration;

    const CHILD_ENV: &str = "GEV_TEST_SWEEP_CHILD";

    struct ChildGuard(Child);

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn sweep_child() {
        if std::env::var_os(CHILD_ENV).is_none() {
            return;
        }
        thread::sleep(Duration::from_secs(30));
    }

    fn spawn_child(sleep: bool) -> ChildGuard {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "update::transaction::sweep::tests::sweep_child",
        ]);
        if sleep {
            command.env(CHILD_ENV, "1");
        }
        ChildGuard(command.spawn().unwrap())
    }

    fn dead_pid() -> u32 {
        let mut child = spawn_child(false);
        let pid = child.0.id();
        child.0.wait().unwrap();
        pid
    }

    fn stage(root: &Path, name: &str) -> PathBuf {
        let path = root.join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("payload"), b"staged bytes").unwrap();
        path
    }

    fn fixture() -> (Staging, PathBuf) {
        // Unique operation name per instance: parallel tests share
        // the process id in Staging names and can share the nonce's
        // clock tick (see the editor fixture).
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let operation = format!(
            "staging-sweep-test-{}",
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let home = Staging::new(&temp, &operation).unwrap();
        let root = home.path().join("root");
        fs::create_dir(&root).unwrap();
        (home, root)
    }

    #[test]
    fn abandoned_staging_is_swept_and_everything_else_is_kept() {
        let (_home, root) = fixture();
        let dead = dead_pid();
        // One orphan per install-root operation, as a kill at each stage
        // would leave them.
        for operation in INSTALL_OPERATIONS {
            stage(&root, &format!(".{operation}-{dead}-12345"));
        }
        // Entries that must survive: this process's own staging, a live
        // child's staging, malformed names, a same-shaped regular file,
        // and plainly unrelated user data and recovery state.
        let own = stage(&root, &format!(".update-{}-12345", std::process::id()));
        let mut live = spawn_child(true);
        let live_stage = stage(&root, &format!(".publish-image-{}-12345", live.0.id()));
        stage(&root, &format!(".update-{dead}"));
        stage(&root, ".prepare-editor-12345-1");
        // Out-of-range pids are never classified, however dead they
        // look: the names did not come from a real transaction.
        let out_of_range = stage(&root, ".update-4294967295-12345");
        let above_pid_t = stage(&root, ".update-2147483648-12345");
        let zero = stage(&root, ".update-0-12345");
        fs::write(root.join(format!(".update-{dead}-99999")), b"not a directory").unwrap();
        fs::write(root.join("keepme.txt"), b"user file").unwrap();
        fs::write(root.join("update-in-progress.toml"), b"journal").unwrap();
        fs::create_dir(root.join("backup")).unwrap();
        fs::create_dir(root.join(format!(".gev-editor-transaction-{}", "ef".repeat(16)))).unwrap();

        assert_eq!(sweep_install(&root), INSTALL_OPERATIONS.len());
        for operation in INSTALL_OPERATIONS {
            assert!(!root.join(format!(".{operation}-{dead}-12345")).exists());
        }
        assert!(own.is_dir());
        assert!(live_stage.is_dir());
        assert!(out_of_range.is_dir());
        assert!(above_pid_t.is_dir());
        assert!(zero.is_dir());
        assert!(root.join("keepme.txt").is_file());
        assert!(root.join("update-in-progress.toml").is_file());
        assert!(root.join("backup").is_dir());

        // Once the live owner is gone its staging becomes abandoned too.
        live.0.kill().unwrap();
        live.0.wait().unwrap();
        assert_eq!(sweep_install(&root), 1);
        assert!(!live_stage.exists());
        assert!(own.is_dir());
    }

    #[test]
    fn repeated_interruptions_do_not_accumulate() {
        let (_home, root) = fixture();
        let dead = dead_pid();
        for round in 0..3 {
            for index in 0..4 {
                stage(
                    &root,
                    &format!(".publish-image-{dead}-{}", 1000 + round * 10 + index),
                );
            }
            assert_eq!(sweep_install(&root), 4);
        }
        let remaining = fs::read_dir(&root)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| staging_pid(name, INSTALL_OPERATIONS).is_some())
            })
            .count();
        assert_eq!(remaining, 0);
    }

    #[test]
    fn registry_sweep_uses_the_registry_operation_set() {
        let (_home, root) = fixture();
        let dead = dead_pid();
        stage(&root, &format!(".prepare-editor-{dead}-777"));
        stage(&root, &format!(".update-{dead}-777"));
        assert_eq!(sweep_registry(&root), 1);
        assert!(!root.join(format!(".prepare-editor-{dead}-777")).exists());
        // An install-root operation name is not registry staging.
        assert!(root.join(format!(".update-{dead}-777")).is_dir());
    }
}

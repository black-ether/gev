//! Central temporary-artifact allocation (M2a).
//!
//! The ownership convention lives in [`crate::paths`]:
//! `<tmp root>/<owner>/<purpose>/<artifact>`. gev-owned test
//! fixtures go under `~/.gev/tmp/gev/tests/` and short-lived
//! runtime artifacts under `~/.gev/tmp/gev/runtime/`, with
//! `GEV_TMP_DIR` replacing the shared tmp root for isolated
//! CI scratch runs. Resolution itself creates nothing;
//! allocation creates only the requested purpose directory and
//! artifact.
//!
//! Test fixtures use RAII guards that remove their own
//! directory on drop (including during unwinding after a
//! panic), so successful runs leave no test directories behind.
//! Runtime artifacts likewise carry a drop guard; the purpose
//! directory itself remains so a future cleanup can operate on
//! the stable owner/purpose boundary. Nothing here removes
//! persistent configuration or recording paths.
//!
//! There is deliberately **no shared-temp fallback** (SE2
//! storage correction B2): when neither a usable home nor an
//! explicit `GEV_TMP_DIR` scratch root resolves, allocation
//! fails explicitly instead of landing in a predictable
//! `<os-temp>/gev-tmp` directory that another user — or a
//! pre-planted symlink — could own. On Unix, gev-owned
//! directories are created with mode 0700 and runtime files
//! with mode 0600 (correction B1); modes are set at creation
//! time only, so pre-existing user-selected directories are
//! never chmodded. Relative scratch roots are resolved to
//! absolute paths at allocation so later working-directory
//! changes cannot redirect cleanup.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::paths;

fn env_get(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

/// Resolve a possibly relative scratch path to an absolute one
/// at allocation time, so a later working-directory change in
/// the process cannot redirect artifact cleanup.
fn absolutize(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    }
}

fn resolve_tests_root_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    paths::tests_tmp_dir_with(get).map(absolutize)
}

fn resolve_runtime_root_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    paths::runtime_tmp_dir_with(get).map(absolutize)
}

/// Create a directory (and any missing parents) with owner-only
/// permissions on Unix: mode 0700 for every directory this call
/// actually creates. Pre-existing directories are left exactly
/// as they are — creation-time mode is not a chmod (B1).
pub(crate) fn create_dir_all_private(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(path)
    }
}

/// Create one directory with owner-only permissions on Unix
/// (mode 0700 at creation; see [`create_dir_all_private`]).
pub(crate) fn create_dir_private(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

/// Apply owner-only creation permissions (mode 0600 on Unix) to
/// an `OpenOptions` builder. The mode applies only when the
/// call creates the file; an existing file keeps its mode.
pub(crate) fn private_file_mode(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options
}

/// The resolved test-fixture root. Captured once per process so
/// an in-process test that temporarily rewrites HOME (under its
/// own lock) cannot redirect or delete another concurrent test's
/// fixture directory. Panics with an explicit message when no
/// usable home and no `GEV_TMP_DIR` override resolve — test
/// allocation fails explicitly rather than falling back to a
/// shared temporary directory (B2).
pub fn tests_root() -> PathBuf {
    if paths::tmp_root_with(&env_get).is_some()
        && env_get(paths::TMP_DIR_ENV)
            .is_some_and(|v| !v.is_empty() && !v.to_string_lossy().trim().is_empty())
    {
        return resolve_tests_root_with(&env_get)
            .expect("GEV_TMP_DIR override resolves a tests root");
    }
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        resolve_tests_root_with(&env_get).expect(
            "gev test allocation requires a usable home directory or GEV_TMP_DIR;              refusing to fall back to a shared temporary directory",
        )
    })
    .clone()
}

/// The resolved runtime-artifact root, read from the current
/// environment at allocation time (child processes each resolve
/// their own scratch/home chain). `None` when neither a usable
/// home nor an explicit scratch-root override resolves (B2);
/// runtime callers degrade gracefully on allocation failure.
pub fn runtime_root() -> Option<PathBuf> {
    resolve_runtime_root_with(&env_get)
}

pub(crate) fn unique_suffix() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}-{n}", std::process::id())
}

fn sanitize_tag(tag: &str) -> String {
    let mut out = String::with_capacity(tag.len());
    for ch in tag.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push_str("fixture");
    }
    out
}

fn create_unique_dir(root: &Path, tag: &str) -> io::Result<PathBuf> {
    create_dir_all_private(root)?;
    let stem = sanitize_tag(tag);
    loop {
        let path = root.join(format!("{stem}-{}", unique_suffix()));
        match create_dir_private(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// A unique test-fixture directory under the gev-owned tests
/// purpose, removed recursively when the guard drops.
pub struct TestDir {
    path: PathBuf,
}

impl TestDir {
    /// Allocate a fresh, uniquely named directory under the
    /// centralized tests root. Concurrent tests are isolated by
    /// process id, timestamp and an in-process counter.
    pub fn new(tag: &str) -> Self {
        let path = create_unique_dir(&tests_root(), tag)
            .unwrap_or_else(|e| panic!("create test temp dir under {:?}: {e}", tests_root()));
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<OsStr> for TestDir {
    fn as_ref(&self) -> &OsStr {
        self.path.as_os_str()
    }
}

impl Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn process_is_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        if pid == 0 || pid > i32::MAX as u32 {
            return true;
        }
        // SAFETY: kill(pid, 0) performs no signal delivery; it only probes
        // existence/permission for this PID. ESRCH is the sole dead verdict.
        let rc = unsafe { libc::kill(pid as i32, 0) };
        if rc == 0 {
            return true;
        }
        io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_INVALID_PARAMETER};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: query-only handle; every successful handle is closed.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            let code = unsafe { GetLastError() };
            return code != ERROR_INVALID_PARAMETER;
        }
        let mut code = 0u32;
        let ok = unsafe { GetExitCodeProcess(handle, &mut code) } != 0;
        unsafe { CloseHandle(handle) };
        !ok || code == 259
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        true
    }
}

/// Best-effort crash cleanup: remove stale `spool-` directories directly under
/// the runtime purpose whose owning process is gone. Symlinks and names that
/// do not carry a parseable PID are never touched; live PIDs are always kept.
fn sweep_stale_runtime_dirs(root: &Path, tag: &str) {
    let prefix = format!("{}-", sanitize_tag(tag));
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        let Some(pid_text) = rest.split('-').next() else {
            continue;
        };
        let Ok(pid) = pid_text.parse::<u32>() else {
            continue;
        };
        if process_is_alive(pid) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        let _ = fs::remove_dir_all(&path);
    }
}

/// A short-lived private runtime directory under the gev-owned
/// runtime purpose, removed recursively when the guard drops.
/// Unix directories are born 0700; Windows directories are born
/// with the protected current-user DACL and verified. Files inside
/// are created exclusively and privately by [`RuntimeDir::create_file`].
pub(crate) struct RuntimeDir {
    path: PathBuf,
}

impl RuntimeDir {
    pub(crate) fn create(tag: &str) -> io::Result<Self> {
        let root = runtime_root().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "cannot allocate a gev runtime directory: no usable home directory and GEV_TMP_DIR is unset (no shared-temp fallback)",
            )
        })?;
        create_dir_all_private(&root)?;
        sweep_stale_runtime_dirs(&root, tag);
        let stem = sanitize_tag(tag);
        loop {
            let path = root.join(format!("{stem}-{}", unique_suffix()));
            match create_private_runtime_dir(&path) {
                Ok(()) => {
                    verify_private_runtime_dir(&path)?;
                    return Ok(Self { path });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn create_file_in(
        root: &Path,
        stem: &str,
        extension: Option<&str>,
    ) -> io::Result<(PathBuf, fs::File)> {
        let stem = sanitize_tag(stem);
        loop {
            let mut name = format!("{stem}-{}", unique_suffix());
            if let Some(ext) = extension {
                name.push('.');
                name.push_str(ext);
            }
            let path = root.join(name);
            match create_private_runtime_file(&path) {
                Ok(file) => return Ok((path, file)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for RuntimeDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn create_private_runtime_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        create_dir_private(path)
    }
    #[cfg(windows)]
    {
        crate::gevcard::winacl::create_protected_directory(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        fs::create_dir(path)
    }
}

fn verify_private_runtime_dir(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        let _ = fs::remove_dir_all(path);
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "runtime directory is not a private directory",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            let _ = fs::remove_dir_all(path);
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "runtime directory permissions are not owner-only",
            ));
        }
    }
    #[cfg(windows)]
    {
        match crate::gevcard::winacl::assess_directory(path) {
            Ok(crate::gevcard::winacl::AclVerdict::Ok) => {}
            _ => {
                let _ = fs::remove_dir_all(path);
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "runtime directory ACL is not private",
                ));
            }
        }
    }
    Ok(())
}

fn create_private_runtime_file(path: &Path) -> io::Result<fs::File> {
    #[cfg(windows)]
    {
        let file = crate::gevcard::winacl::create_protected_temp(path)?;
        if !crate::gevcard::winacl::verify_landed(path) {
            drop(file);
            let _ = fs::remove_file(path);
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "runtime file ACL is not private",
            ));
        }
        Ok(file)
    }
    #[cfg(not(windows))]
    {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let file = private_file_mode(&mut options).open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(path)?.permissions().mode() & 0o077;
            if mode != 0 {
                drop(file);
                let _ = fs::remove_file(path);
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "runtime file permissions are not owner-only",
                ));
            }
        }
        Ok(file)
    }
}

/// A short-lived runtime artifact under the gev-owned runtime
/// purpose, removed when the guard drops.
pub struct RuntimeFile {
    path: PathBuf,
}

impl RuntimeFile {
    /// Write `bytes` to a fresh file named `stem` plus optional
    /// `extension` under the runtime root. Creates the runtime
    /// purpose directory if needed; never overwrites an existing
    /// artifact.
    pub fn create(stem: &str, extension: Option<&str>, bytes: &[u8]) -> io::Result<Self> {
        Self::create_under(runtime_root(), stem, extension, bytes)
    }

    fn create_under(
        root: Option<PathBuf>,
        stem: &str,
        extension: Option<&str>,
        bytes: &[u8],
    ) -> io::Result<Self> {
        let root = root.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "cannot allocate a gev runtime artifact: no usable home directory                  and GEV_TMP_DIR is unset (no shared-temp fallback)",
            )
        })?;
        create_dir_all_private(&root)?;
        let stem = sanitize_tag(stem);
        loop {
            let mut name = format!("{stem}-{}", unique_suffix());
            if let Some(ext) = extension {
                name.push('.');
                name.push_str(ext);
            }
            let path = root.join(name);
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            match private_file_mode(&mut options).open(&path) {
                Ok(mut file) => {
                    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
                        let _ = fs::remove_file(&path);
                        return Err(e);
                    }
                    return Ok(Self { path });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for RuntimeFile {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<OsStr> for RuntimeFile {
    fn as_ref(&self) -> &OsStr {
        self.path.as_os_str()
    }
}

impl Deref for RuntimeFile {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl Drop for RuntimeFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dir_lives_under_owner_purpose_and_removes_on_drop() {
        let root = tests_root();
        let dir = TestDir::new("drop/check");
        let path = dir.path().to_path_buf();
        assert!(path.starts_with(&root), "{path:?} not under {root:?}");
        assert!(root.ends_with(Path::new("gev").join("tests")), "{root:?}");
        assert!(path.is_dir());
        drop(dir);
        assert!(!path.exists(), "test fixture directory is removed on drop");
    }

    #[test]
    fn concurrent_test_dirs_are_unique_and_isolated() {
        let dirs: Vec<TestDir> = (0..8).map(|_| TestDir::new("parallel")).collect();
        let mut paths: Vec<PathBuf> = dirs.iter().map(|d| d.path().to_path_buf()).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), 8, "every fixture gets its own directory");
        for dir in &dirs {
            fs::write(dir.join("marker"), b"x").unwrap();
        }
        for dir in &dirs {
            assert_eq!(fs::read(dir.join("marker")).unwrap(), b"x");
        }
    }

    #[test]
    fn runtime_file_lives_under_runtime_purpose_and_removes_on_drop() {
        let root = runtime_root().expect("runtime root resolves in the test environment");
        let file = RuntimeFile::create("snapshot", Some("rs"), b"fn a() {}\n").unwrap();
        let path = file.path().to_path_buf();
        assert!(path.starts_with(&root), "{path:?} not under {root:?}");
        assert!(root.ends_with(Path::new("gev").join("runtime")), "{root:?}");
        assert!(path.to_string_lossy().ends_with(".rs"));
        assert_eq!(fs::read(&path).unwrap(), b"fn a() {}\n");
        drop(file);
        assert!(!path.exists(), "runtime artifact is removed on drop");
    }

    // ---- SE2 storage corrections (B1/B2) ----

    fn fake_env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: std::collections::HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn missing_home_and_no_override_resolve_nothing() {
        // B2: no usable home and no scratch override must fail
        // allocation explicitly — never resolve into a shared
        // temporary directory.
        let get = fake_env(&[]);
        assert_eq!(resolve_tests_root_with(&get), None);
        assert_eq!(resolve_runtime_root_with(&get), None);
        // Runtime allocation reports the failure as an error
        // (runtime callers degrade gracefully on it).
        match RuntimeFile::create_under(None, "snapshot", Some("rs"), b"x") {
            Ok(_) => panic!("allocation without a root must fail"),
            Err(err) => assert_eq!(err.kind(), io::ErrorKind::NotFound),
        }
    }

    #[test]
    fn whitespace_only_tmp_override_is_unset() {
        let blank = fake_env(&[("GEV_TMP_DIR", "   ")]);
        assert_eq!(resolve_tests_root_with(&blank), None);
        let with_home = fake_env(&[("HOME", "/home/tester"), ("GEV_TMP_DIR", " \t ")]);
        let root = resolve_tests_root_with(&with_home).expect("home chain resolves");
        assert!(
            root.ends_with(Path::new(".gev").join("tmp").join("gev").join("tests")),
            "whitespace override falls back to the home chain: {root:?}"
        );
    }

    #[test]
    fn relative_scratch_override_is_absolutized_at_allocation() {
        let get = fake_env(&[("GEV_TMP_DIR", "relative-scratch")]);
        let root = resolve_runtime_root_with(&get).expect("override resolves");
        assert!(root.is_absolute(), "resolved root must be absolute: {root:?}");
        assert!(root.ends_with(Path::new("relative-scratch").join("gev").join("runtime")));
    }

    #[test]
    fn planted_symlink_at_old_fallback_location_is_never_used() {
        // B2 regression for the reproduced symlink scenario: the
        // old code fell back to the predictable
        // `<os-temp>/gev-tmp`; a pre-planted symlink there must
        // receive nothing, because the path is never resolved.
        let scratch = std::env::temp_dir().join(format!(
            "gev-b2-symlink-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&scratch);
        fs::create_dir_all(&scratch).unwrap();
        let target = scratch.join("target");
        fs::create_dir_all(&target).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, scratch.join("gev-tmp")).unwrap();

        let get = fake_env(&[]);
        assert_eq!(resolve_runtime_root_with(&get), None);
        assert!(RuntimeFile::create_under(None, "snapshot", None, b"x").is_err());
        assert!(
            fs::read_dir(&target).unwrap().next().is_none(),
            "nothing may be written through the planted symlink target"
        );
        let _ = fs::remove_dir_all(&scratch);
    }

    #[cfg(unix)]
    #[test]
    fn created_dirs_and_runtime_files_are_owner_only_under_umask_022() {
        use std::os::unix::fs::PermissionsExt as _;
        let previous = unsafe { libc::umask(0o022) };
        let root = std::env::temp_dir().join(format!(
            "gev-b1-modes-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let result = (|| {
            let dir = create_unique_dir(&root.join("gev").join("tests"), "modes")?;
            let dir_mode = fs::metadata(&dir)?.permissions().mode() & 0o777;
            let file = RuntimeFile::create_under(
                Some(root.join("gev").join("runtime")),
                "snapshot",
                Some("rs"),
                b"fn a() {}\n",
            )?;
            let file_mode = fs::metadata(file.path())?.permissions().mode() & 0o777;
            io::Result::Ok((dir_mode, file_mode))
        })();
        unsafe { libc::umask(previous) };
        let (dir_mode, file_mode) = result.unwrap();
        assert_eq!(dir_mode, 0o700, "gev-owned artifact directory mode");
        assert_eq!(file_mode, 0o600, "runtime artifact file mode");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_spool_directory_from_dead_process_is_swept_but_live_is_kept() {
        let root = runtime_root().expect("runtime root resolves in tests");
        create_dir_all_private(&root).unwrap();
        let mut child = if cfg!(windows) {
            std::process::Command::new("cmd")
                .args(["/C", "exit", "0"])
                .spawn()
        } else {
            std::process::Command::new("sh")
                .args(["-c", "exit 0"])
                .spawn()
        }
        .unwrap();
        let dead = child.id();
        child.wait().unwrap();
        drop(child);
        let stale = root.join(format!("spool-{dead}-0-0"));
        let live = root.join(format!(
            "spool-{}-424242-0",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&stale);
        let _ = fs::remove_dir_all(&live);
        fs::create_dir(&stale).unwrap();
        fs::write(stale.join("output.txt"), b"stale").unwrap();
        fs::create_dir(&live).unwrap();
        fs::write(live.join("output.txt"), b"live").unwrap();
        let fresh = RuntimeDir::create("spool").unwrap();
        assert!(!stale.exists(), "dead process spool directory is swept");
        assert!(live.exists(), "live process spool directory is kept");
        drop(fresh);
        let _ = fs::remove_dir_all(&live);
    }

}

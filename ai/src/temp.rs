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

fn fallback_root() -> PathBuf {
    std::env::temp_dir().join("gev-tmp")
}

fn purpose_dir(purpose: &str) -> PathBuf {
    paths::owned_tmp_dir_with(&env_get, paths::TMP_OWNER, purpose)
        .unwrap_or_else(|| fallback_root().join(paths::TMP_OWNER).join(purpose))
}

/// The resolved test-fixture root. Captured once per process so
/// an in-process test that temporarily rewrites HOME (under its
/// own lock) cannot redirect or delete another concurrent test's
/// fixture directory.
pub fn tests_root() -> PathBuf {
    if let Some(dir) = env_get(paths::TMP_DIR_ENV).filter(|v| !v.is_empty()) {
        return PathBuf::from(dir)
            .join(paths::TMP_OWNER)
            .join(paths::TMP_TESTS);
    }
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = paths::data_dir_with(&env_get)
            .map(|dir| dir.join("tmp"))
            .unwrap_or_else(fallback_root);
        root.join(paths::TMP_OWNER).join(paths::TMP_TESTS)
    })
    .clone()
}

/// The resolved runtime-artifact root, read from the current
/// environment at allocation time (child processes each resolve
/// their own scratch/home chain).
pub fn runtime_root() -> PathBuf {
    purpose_dir(paths::TMP_RUNTIME)
}

fn unique_suffix() -> String {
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
    fs::create_dir_all(root)?;
    let stem = sanitize_tag(tag);
    loop {
        let path = root.join(format!("{stem}-{}", unique_suffix()));
        match fs::create_dir(&path) {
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
        let root = runtime_root();
        fs::create_dir_all(&root)?;
        let stem = sanitize_tag(stem);
        loop {
            let mut name = format!("{stem}-{}", unique_suffix());
            if let Some(ext) = extension {
                name.push('.');
                name.push_str(ext);
            }
            let path = root.join(name);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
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
        let root = runtime_root();
        let file = RuntimeFile::create("snapshot", Some("rs"), b"fn a() {}\n").unwrap();
        let path = file.path().to_path_buf();
        assert!(path.starts_with(&root), "{path:?} not under {root:?}");
        assert!(root.ends_with(Path::new("gev").join("runtime")), "{root:?}");
        assert!(path.to_string_lossy().ends_with(".rs"));
        assert_eq!(fs::read(&path).unwrap(), b"fn a() {}\n");
        drop(file);
        assert!(!path.exists(), "runtime artifact is removed on drop");
    }
}

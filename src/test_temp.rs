//! Test-only temporary fixture allocation for the rrg package.
//! rrg is dependency-independent of gev-ai, so it mirrors the
//! same ownership layout: `<GEV_TMP_DIR or ~/.gev/tmp>/gev/tests/`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

fn env_nonempty(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

/// A whitespace-only value is treated as unset (SE2 storage
/// correction, mirroring `gev_ai::paths`).
fn env_nonblank(name: &str) -> Option<std::ffi::OsString> {
    env_nonempty(name).filter(|v| !v.to_string_lossy().trim().is_empty())
}

fn absolutize(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    }
}

fn resolve_tests_root_with(
    get: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let nonblank =
        |name: &str| get(name).filter(|v| !v.is_empty() && !v.to_string_lossy().trim().is_empty());
    if let Some(dir) = nonblank("GEV_TMP_DIR") {
        return Some(absolutize(PathBuf::from(dir)).join("gev").join("tests"));
    }
    let home = nonblank("HOME").map(PathBuf::from).or_else(|| {
        nonblank("USERPROFILE").map(PathBuf::from).or_else(|| {
            match (nonblank("HOMEDRIVE"), nonblank("HOMEPATH")) {
                (Some(drive), Some(path)) => {
                    let mut joined = drive;
                    joined.push(path);
                    Some(PathBuf::from(joined))
                }
                _ => None,
            }
        })
    });
    home.map(|h| absolutize(h.join(".gev").join("tmp")).join("gev").join("tests"))
}

fn tests_root() -> PathBuf {
    if env_nonblank("GEV_TMP_DIR").is_some() {
        return resolve_tests_root_with(&env_nonempty)
            .expect("GEV_TMP_DIR override resolves a tests root");
    }
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        resolve_tests_root_with(&env_nonempty).expect(
            "rrg test allocation requires a usable home directory or GEV_TMP_DIR;              refusing to fall back to a shared temporary directory",
        )
    })
    .clone()
}

/// Create directories with owner-only permissions on Unix
/// (0700 at creation time; pre-existing directories are never
/// chmodded). Mirrors the gev-ai storage posture (SE2-B1).
fn create_dir_all_private(path: &Path) -> std::io::Result<()> {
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

fn create_dir_private(path: &Path) -> std::io::Result<()> {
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

pub(crate) struct TestDir {
    path: PathBuf,
}

impl TestDir {
    pub(crate) fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let root = tests_root();
        create_dir_all_private(&root).unwrap();
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tag: String = tag
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = root.join(format!(
            "{tag}-{}-{nanos}-{n}",
            std::process::id()
        ));
        create_dir_private(&path).unwrap();
        TestDir { path }
    }
}

impl std::ops::Deref for TestDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<std::ffi::OsStr> for TestDir {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.path.as_os_str()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn fake_env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<std::ffi::OsString> {
        let map: HashMap<String, std::ffi::OsString> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), std::ffi::OsString::from(v)))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn missing_home_and_no_override_resolve_nothing() {
        // B2: no shared-temp fallback.
        assert_eq!(resolve_tests_root_with(&fake_env(&[])), None);
        assert_eq!(
            resolve_tests_root_with(&fake_env(&[("GEV_TMP_DIR", "   ")])),
            None,
            "whitespace-only override is unset"
        );
    }

    #[test]
    fn relative_override_is_absolutized() {
        let root = resolve_tests_root_with(&fake_env(&[("GEV_TMP_DIR", "scratch")]))
            .expect("override resolves");
        assert!(root.is_absolute());
        assert!(root.ends_with(Path::new("scratch").join("gev").join("tests")));
    }

    #[cfg(unix)]
    #[test]
    fn created_test_dirs_are_owner_only() {
        // The creation mode caps at 0700 regardless of umask
        // (under the conventional umask 022 an uncapped create
        // would yield 0755, which is what this guards against).
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TestDir::new("mode-check");
        let mode = fs::metadata(&*dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }
}

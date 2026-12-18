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

fn tests_root() -> PathBuf {
    if let Some(dir) = env_nonempty("GEV_TMP_DIR") {
        return PathBuf::from(dir).join("gev").join("tests");
    }
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let home = env_nonempty("HOME").map(PathBuf::from).or_else(|| {
            env_nonempty("USERPROFILE").map(PathBuf::from).or_else(|| {
                match (env_nonempty("HOMEDRIVE"), env_nonempty("HOMEPATH")) {
                    (Some(drive), Some(path)) => {
                        let mut joined = drive;
                        joined.push(path);
                        Some(PathBuf::from(joined))
                    }
                    _ => None,
                }
            })
        });
        let tmp = home
            .map(|h| h.join(".gev").join("tmp"))
            .unwrap_or_else(|| std::env::temp_dir().join("gev-tmp"));
        tmp.join("gev").join("tests")
    })
    .clone()
}

pub(crate) struct TestDir {
    path: PathBuf,
}

impl TestDir {
    pub(crate) fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let root = tests_root();
        fs::create_dir_all(&root).unwrap();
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
        fs::create_dir(&path).unwrap();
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

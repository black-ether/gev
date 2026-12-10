//! Identities of the exact bundle files eligible to reach live paths.

use super::{archive, Target, MAX_METADATA};
use crate::extensions::open_managed_file;
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::io::{self, Read};
use std::path::Path;

/// The serialized identity is suitable for binding a private staged file to
/// an installation journal. A checksum of a different file of the same size
/// is never interchangeable.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::update) struct FileSeal {
    bytes: u64,
    sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mode: Option<u32>,
}

impl FileSeal {
    /// Byte identity, ignoring the platform permission bits a copy may
    /// legitimately carry. Two files with the same length and digest are
    /// the same image; any other pairing is a different image.
    pub(in crate::update) fn same_bytes(&self, other: &Self) -> bool {
        self.bytes == other.bytes && self.sha256 == other.sha256
    }

    pub(in crate::update) fn of_bytes(bytes: &[u8]) -> Self {
        Self::finish(
            bytes.len() as u64,
            ring::digest::digest(&SHA256, bytes).as_ref(),
        )
    }

    fn finish(bytes: u64, digest: &[u8]) -> Self {
        let mut sha256 = String::with_capacity(64);
        for byte in digest {
            write!(&mut sha256, "{byte:02x}").expect("writing to a String cannot fail");
        }
        Self { bytes, sha256, mode: None }
    }

    pub(in crate::update) fn read(root: &Path, relative: &str, limit: u64) -> io::Result<Self> {
        Self::read_file(open_managed_file(root, relative)?, limit)
    }

    pub(in crate::update) fn read_executable(root: &Path, relative: &str) -> io::Result<Self> {
        Self::seal_file(open_managed_file(root, relative)?)
    }

    /// Seal an executable at an arbitrary path — the running core, whose
    /// file may be a Cargo hard link into the build cache and so cannot
    /// pass the managed-file link checks that guard managed directories.
    pub(in crate::update) fn read_executable_path(path: &Path) -> io::Result<Self> {
        Self::seal_file(std::fs::File::open(path)?)
    }

    fn seal_file(input: std::fs::File) -> io::Result<Self> {
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            Some(input.metadata()?.permissions().mode() & 0o7777)
        };
        #[cfg(not(unix))]
        let mode = None;
        let mut seal = Self::read_file(input, archive::MAX_EXECUTABLE)?;
        seal.mode = mode;
        Ok(seal)
    }

    fn read_file(input: std::fs::File, limit: u64) -> io::Result<Self> {
        let mut input = input.take(limit + 1);
        let mut hash = Context::new(&SHA256);
        let mut bytes = 0;
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            bytes += count as u64;
            if bytes > limit {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "file exceeds its staging limit",
                ));
            }
            hash.update(&buffer[..count]);
        }
        Ok(Self::finish(bytes, hash.finish().as_ref()))
    }
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BundleSeal {
    release: FileSeal,
    core: FileSeal,
    /// Component seals are present exactly when the component is in
    /// the staged set (A9.3b); a full-set seal serializes exactly as
    /// before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    companion: Option<FileSeal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    editor: Option<FileSeal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    editor_manifest: Option<FileSeal>,
}

impl BundleSeal {
    /// Whether this seal covers an editor payload — exactly when
    /// the prepared set included one.
    pub(super) fn has_editor(&self) -> bool {
        self.editor.is_some()
    }

    pub(super) fn verify_copies(
        &self,
        binaries: &Path,
        editor: Option<&Path>,
        target: Target,
    ) -> Result<(), String> {
        let verify = |actual: io::Result<FileSeal>, name, expected: &FileSeal| {
            if actual.map_err(|e| e.to_string())? != *expected {
                return Err(format!("transaction copy no longer matches sealed {name}"));
            }
            Ok(())
        };
        verify(FileSeal::read_executable(binaries, target.core), target.core, &self.core)?;
        // The transaction's after image holds exactly the target set:
        // a companion staged there must match its seal, and a set
        // without the companion stages nothing to check.
        if let Some(companion) = &self.companion {
            verify(
                FileSeal::read_executable(binaries, target.companion),
                target.companion,
                companion,
            )?;
        }
        if let Some(editor) = editor {
            let (Some(sealed), Some(manifest)) = (&self.editor, &self.editor_manifest) else {
                return Err("editor copy staged without an editor seal".into());
            };
            verify(FileSeal::read_executable(editor, target.editor), target.editor, sealed)?;
            verify(
                FileSeal::read(editor, "extension.toml", MAX_METADATA),
                "extension.toml",
                manifest,
            )?;
        }
        Ok(())
    }

    pub(super) fn read(
        root: &Path,
        target: Target,
        companion: bool,
        editor: bool,
    ) -> Result<Self, String> {
        let file = |name: &str, limit| {
            FileSeal::read(root, name, limit)
                .map_err(|e| format!("cannot verify staged {name}: {e}"))
        };
        let executable = |name: &str| {
            FileSeal::read_executable(root, name)
                .map_err(|e| format!("cannot verify staged {name}: {e}"))
        };
        Ok(Self {
            release: file("release.toml", MAX_METADATA)?,
            core: executable(&format!("bin/{}", target.core))?,
            companion: companion
                .then(|| executable(&format!("bin/{}", target.companion)))
                .transpose()?,
            editor: editor
                .then(|| executable(&format!("{}/{}", archive::EDITOR_DIR, target.editor)))
                .transpose()?,
            editor_manifest: editor
                .then(|| {
                    file(
                        &format!("{}/extension.toml", archive::EDITOR_DIR),
                        MAX_METADATA,
                    )
                })
                .transpose()?,
        })
    }

    pub(super) fn verify(
        &self,
        root: &Path,
        target: Target,
        companion: bool,
        editor: bool,
    ) -> Result<(), String> {
        let actual = Self::read(root, target, companion, editor)?;
        if actual == *self {
            Ok(())
        } else {
            Err("verified update staging changed".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::{publish_managed, Staging};
    use std::fs;
    use std::io::Write;
    use std::process::{Child, Command};
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn prepared_bundle_seal_rejects_changes_of_the_same_length() {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let scratch = Staging::new(&temp, "bundle-seal").unwrap();
        let root = scratch.path();
        let target = Target::native().unwrap();
        fs::create_dir(root.join("bin")).unwrap();
        fs::create_dir_all(root.join(archive::EDITOR_DIR)).unwrap();
        for (path, bytes) in [
            (root.join("release.toml"), b"release".as_slice()),
            (root.join("bin").join(target.core), b"core"),
            (root.join("bin").join(target.companion), b"companion"),
            (
                root.join(archive::EDITOR_DIR).join(target.editor),
                b"editor",
            ),
            (
                root.join(archive::EDITOR_DIR).join("extension.toml"),
                b"extension",
            ),
        ] {
            fs::write(path, bytes).unwrap();
        }
        let seal = BundleSeal::read(root, target, true, true).unwrap();
        let recorded = toml::to_string(&seal).unwrap();
        let seal: BundleSeal = toml::from_str(&recorded).unwrap();
        seal.verify(root, target, true, true).unwrap();
        fs::write(root.join("bin").join(target.core), b"Core").unwrap();
        assert!(seal
            .verify(root, target, true, true)
            .unwrap_err()
            .contains("staging changed"));
    }

    struct RunningImage(Child);

    impl Drop for RunningImage {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    const CHILD_READY: &str = "GEV_TEST_MAPPED_IMAGE_READY";

    #[test]
    fn mapped_child() {
        let Some(ready) = std::env::var_os(CHILD_READY) else {
            return;
        };
        fs::write(ready, b"running").unwrap();
        thread::sleep(Duration::from_secs(30));
    }

    #[test]
    fn native_rename_preserves_a_running_image_and_publishes_new_bytes() {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let scratch = Staging::new(&temp, "mapped-image").unwrap();
        let root = scratch.path();
        let name = format!("running{}", std::env::consts::EXE_SUFFIX);
        let pending = format!("replacement{}", std::env::consts::EXE_SUFFIX);
        let displaced = format!("retired{}", std::env::consts::EXE_SUFFIX);
        let running = root.join(&name);
        let replacement = root.join(&pending);
        let retired = root.join(&displaced);
        let original = std::env::current_exe().unwrap();
        fs::copy(&original, &running).unwrap();
        fs::copy(&original, &replacement).unwrap();
        // A trailing overlay keeps the test binary executable and changes its
        // seal. Native publication deliberately does not overwrite the old file.
        fs::OpenOptions::new()
            .append(true)
            .open(&replacement)
            .unwrap()
            .write_all(b"A9")
            .unwrap();
        let before = FileSeal::read(root, &name, archive::MAX_EXECUTABLE).unwrap();
        let after = FileSeal::read(root, &pending, archive::MAX_EXECUTABLE).unwrap();
        let ready = root.join("ready");
        let mut child = RunningImage(
            Command::new(&running)
                .args(["--exact", "update::seal::tests::mapped_child"])
                .env(CHILD_READY, &ready)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.is_file() {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "mapped child exited before signalling"
            );
            assert!(Instant::now() < deadline, "mapped child never signalled");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(publish_managed(&replacement, &running).is_err());
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
            let restrictive = fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(&running)
                .unwrap();
            assert!(publish_managed(&running, &retired).is_err());
            assert!(running.exists());
            drop(restrictive);
        }
        publish_managed(&running, &retired).unwrap();
        assert!(!running.exists());
        publish_managed(&replacement, &running).unwrap();
        assert!(child.0.try_wait().unwrap().is_none());
        assert_eq!(
            FileSeal::read(root, &displaced, archive::MAX_EXECUTABLE).unwrap(),
            before
        );
        assert_eq!(
            FileSeal::read(root, &name, archive::MAX_EXECUTABLE).unwrap(),
            after
        );
        drop(child);
        fs::remove_file(retired).unwrap();
    }
}

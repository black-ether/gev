//! Test support (A6e-E4 follow-up): the one
//! fixture operation integration tests cannot
//! perform through the public surface — putting
//! a staging directory under the controlled
//! descriptor the credential store's directory
//! rule expects, so a real file store staged in
//! a fresh directory is judged on a descriptor
//! the test chose, not on whatever the host's
//! temp folder bequeathed it (the E1 follow-up
//! finding: a directory created under %TEMP%
//! inherits ACLs that can carry outsider write
//! ACEs the rule rightly refuses).
//!
//! This module exists only in test builds: it
//! is compiled under `cfg(test)` for the lib's
//! own tests and under the non-default
//! `test-support` feature for integration
//! tests (enabled by the dev-dependency
//! self-reference in Cargo.toml). A default or
//! release build contains none of it. It is
//! `#[doc(hidden)]`: fixture plumbing, not API.

use std::io;
use std::path::Path;

/// Put `path` (an existing directory) under the
/// controlled fixture descriptor: on Windows,
/// the intended directory descriptor (owner:
/// the token's user; DACL: protected, the
/// intended three at full access — the winacl
/// implementation the lib's own tests use, not
/// a second copy of it); on Unix, the
/// established fixture mode, 0o755 (not group-
/// or world-writable, whatever the ambient
/// umask produced); on any other platform, a
/// no-op. What is applied is the descriptor the
/// store's posture rule accepts on its merits —
/// this never weakens a descriptor, it replaces
/// an inherited one with the controlled one.
pub fn apply_controlled_directory_descriptor(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    let result = super::winacl::apply_fixture_directory_descriptor(path);
    #[cfg(unix)]
    let result = {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
    };
    #[cfg(not(any(windows, unix)))]
    let result = {
        let _ = path;
        Ok(())
    };
    result
}

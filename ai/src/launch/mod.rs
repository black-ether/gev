//! Restricted Windows launch interface and launcher-owned encoding.
//!
//! This module is the narrow launch boundary for the first two migrated CLI
//! consumers (extension dispatch and the rrg outline launch). It receives an
//! already-selected absolute program, argv, an explicit replacement
//! environment (or inheritance), cwd and stdio policy, and a console policy.
//! It never searches PATH or PATHEXT, applies a shell, re-canonicalizes the
//! program or adds a retry.
//!
//! The child owns its process handle and any untaken output readers.
//! Dropping it closes those handles without terminating the process.

use std::ffi::OsString;
use std::path::PathBuf;

pub(crate) mod windows;

pub use windows::{launch, Child, ChildStderr, ChildStdout};

/// Child standard-stream policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stdio {
    /// Use the parent's existing standard handle.
    Inherit,
    /// Connect the stream to the null device.
    Null,
    /// Create an anonymous pipe. Output readers can be taken from the child.
    /// Stdin has no parent writer and supplies immediate EOF.
    Pipe,
}

/// Console-creation policy for the child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Console {
    /// Preserve the parent's console.
    Parent,
    /// Request a hidden console (the candidate H2 captured-run policy).
    Hidden,
}

/// Child environment policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Environment {
    /// Inherit the parent environment.
    Inherit,
    /// Replace the environment with these exact entries; an empty list is
    /// the explicit cleared environment.
    Replace(Vec<(OsString, OsString)>),
}

/// The complete restricted launch request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    /// Already-selected absolute executable path. It is passed as the
    /// application identity and is never searched, extended or canonicalized.
    pub program: PathBuf,
    /// Exact argv after the program identity.
    pub args: Vec<OsString>,
    /// Inherited or complete replacement environment.
    pub env: Environment,
    /// Working directory, or `None` to inherit the parent's.
    pub cwd: Option<PathBuf>,
    pub stdin: Stdio,
    pub stdout: Stdio,
    pub stderr: Stdio,
    pub console: Console,
}

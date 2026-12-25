//! Windows shell resolution, prepared-request transport and execution.
//!
//! This module is the Windows counterpart of `unix_shell.rs`: it sits
//! between the pinned SE1 request contract and the accepted SE2b.1 Windows
//! supervisor. It resolves a supported Windows shell against a supplied
//! environment (never the process environment), builds the complete
//! explicit UTF-16 environment block and command line, validates the
//! actual transport representation before any custody reservation or
//! native acquisition, and translates a [`PreparedExecRequest`] into a
//! fresh process specification.
//!
//! Resolution is explicit supported selection first, then verified native
//! Git Bash (known Git for Windows installation roots and verified PATH
//! candidates), then PowerShell 7 (`pwsh.exe` on PATH). WSL launchers
//! (`System32`, `Sysnative`, `WindowsApps`) are excluded, arbitrary
//! `bash.exe` is never treated as native Git Bash, explicit `sh` and
//! unsupported shells are refused, and PowerShell 5.1 is refused with the
//! deferred generation-only carve-out. Discovery fallback happens only
//! while resolving; a failed command never retries another shell.
//!
//! Git Bash uses a fixed constant runner passed as `-c`; command text is
//! carried only in `GEV_INTERNAL_SHELL_COMMAND`, injected after preparation
//! policy, removed from the shell environment before the command source is
//! evaluated, and absent from the user command's environment. This avoids
//! the Git Bash/MSYS argv truncation boundary (observed around 8 KiB) and
//! adds no script file or second shell layer. The launcher derives
//! MSYSTEM, EXEPATH, HOME (unless prepared) and Git's PATH prefix
//! after the explicit environment is installed. PowerShell 7 uses
//! `-NoLogo -NoProfile -NonInteractive -EncodedCommand` with UTF-16LE
//! Base64 source that begins with a BOM-free UTF-8 `[Console]::OutputEncoding`
//! statement, so captured stdout and stderr are UTF-8 regardless of the
//! inherited console code page; `-ExecutionPolicy Bypass` is never used.
//!
//! Transport capacity is validated against the exact UTF-16 command line
//! (including terminator) and environment block (including terminators)
//! before acquisition. Overlong requests are rejected naming the
//! applicable limit, with no truncation, script-file fallback or retry.
//! Invalid environment entries are dropped while preparation continues
//! with the rest. Existing console creation behaviour is intentionally
//! unchanged.

mod resolution;
mod encoding;
mod executor;

pub use super::super::custody::{ResourceState, ResourceStatus};
pub use resolution::{resolve_windows_shell, ShellSelection};
pub use encoding::{
    prepare_shell_and_env, PreparedShellEnv, WINDOWS_COMMAND_LINE_MAX_UTF16,
    WINDOWS_ENV_BLOCK_MAX_UTF16,
};
pub use executor::{WindowsShellExecutor, SNAPSHOT_MIN_INTERVAL, SNAPSHOT_MIN_NEW_BYTES};

/// Doc-hidden native reservation-path verification helpers. Present only in
/// `test-support` builds; production builds carry no counter.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub mod test_support {
    use std::sync::atomic::Ordering;

    pub fn process_creation_attempts() -> usize {
        super::super::PROCESS_CREATION_ATTEMPTS.load(Ordering::SeqCst)
    }

    pub fn reset_process_creation_attempts() {
        super::super::PROCESS_CREATION_ATTEMPTS.store(0, Ordering::SeqCst);
    }
}
#[allow(unused_imports)]
pub(crate) use encoding::{
    build_windows_environment_block, spec_from_prepared,
    GIT_BASH_COMMAND_ENV, GIT_BASH_RUNNER,
};
#[cfg(test)]
pub(crate) use executor::execute_prepared;

#[cfg(test)]
use encoding::{
    base64_encode, build_windows_command_line, git_bash_invocation_args, powershell_command_source,
    powershell_encoded_command, sanitize_transport_env, POWERSHELL_UTF8_OUTPUT_PREAMBLE,
};
#[cfg(test)]
use executor::ProgressMailbox;
#[cfg(test)]
use resolution::{env_value, find_pwsh};
#[cfg(test)]
use std::ffi::{OsStr, OsString};
#[cfg(test)]
use std::os::windows::ffi::OsStringExt;
#[cfg(test)]
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::time::Instant;
#[cfg(test)]
use super::super::{
    collector::BoundedCollector, DispatchId, ExecDialect, PreparedExecRequest, ResolvedShell,
    ShellExecutor,
};

#[cfg(test)]
mod tests;

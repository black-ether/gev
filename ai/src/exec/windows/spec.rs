use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::super::{CleanupStatus, ExecOutcome, ExecResult, ExecutionId, OutputExcerpt};
use super::lease::{AssignmentState, ResumeState};
#[cfg(test)]
use super::lease::WindowsChildStdio;


/// Explicit specification for one supervised Windows process (SE2b.1b).
///
/// The caller supplies already prepared absolute executable/cwd paths, a
/// mutable NUL-terminated UTF-16 command line, a double-NUL-terminated UTF-16
/// environment block. Native standard handles are prepared after admission.
pub(crate) struct WindowsProcessSpec {
    pub execution_id: ExecutionId,
    pub application: PathBuf,
    pub command_line: Vec<u16>,
    pub cwd: PathBuf,
    pub environment_block: Vec<u16>,
    pub timeout: Duration,
    pub timeout_clamped: bool,
    /// Only component tests supply their own independently owned endpoints.
    #[cfg(test)]
    pub(super) stdio: Option<WindowsChildStdio>,
}

/// Result of one supervised process together with the truthful state/proof
/// facts used by the 1b native regressions.
#[derive(Debug)]
pub(crate) struct WindowsProcessRun {
    pub(crate) result: ExecResult,
    pub(crate) assignment_state: AssignmentState,
    pub(crate) resume_state: ResumeState,
    pub(crate) leader_exit_known: bool,
    pub(crate) live_members: Option<usize>,
}

pub(super) fn validate_absolute_path(path: &Path) -> Result<Vec<u16>, String> {
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return Err(
            "application and working-directory paths must be non-empty absolute paths".to_string(),
        );
    }
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err("paths must not contain an embedded NUL".to_string());
    }
    wide.push(0);
    Ok(wide)
}

pub(super) fn validate_command_line(command_line: &[u16]) -> Result<(), String> {
    if command_line.len() < 2 || *command_line.last().unwrap_or(&1) != 0 {
        return Err("command line must be non-empty and NUL-terminated".to_string());
    }
    if command_line[..command_line.len() - 1].contains(&0) {
        return Err("command line must not contain an interior NUL".to_string());
    }
    Ok(())
}

pub(super) fn validate_environment_block(block: &[u16]) -> Result<(), String> {
    if block.len() < 2 || block[block.len() - 1] != 0 || block[block.len() - 2] != 0 {
        return Err("environment block must be double-NUL-terminated UTF-16".to_string());
    }
    let body = &block[..block.len() - 2];
    if body.is_empty() {
        return Ok(());
    }
    let mut entry_start = 0usize;
    for index in 0..=body.len() {
        let at_end = index == body.len();
        if at_end || body[index] == 0 {
            let entry = &body[entry_start..index];
            if entry.is_empty() {
                return Err("environment block must not contain empty entries".to_string());
            }
            if !entry.contains(&(b'=' as u16)) {
                return Err("environment entries must be KEY=VALUE pairs".to_string());
            }
            entry_start = index + 1;
        }
    }
    Ok(())
}

pub(super) fn pre_spawn_run(
    execution_id: ExecutionId,
    timeout_clamped: bool,
    started: Instant,
    outcome: ExecOutcome,
    cleanup: CleanupStatus,
) -> WindowsProcessRun {
    WindowsProcessRun {
        result: ExecResult {
            execution_id,
            outcome,
            duration: started.elapsed(),
            timeout_clamped,
            output: OutputExcerpt::empty(),
            redactions: 0,
            cleanup,
            custody_id: None,
            stream: None,
        },
        assignment_state: AssignmentState::NotAttempted,
        resume_state: ResumeState::NotAttempted,
        leader_exit_known: false,
        live_members: None,
    }
}

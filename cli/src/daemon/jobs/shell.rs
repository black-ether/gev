use std::path::{Path, PathBuf};
use std::time::Duration;

use gev_ai::client::{AiConfig, MAX_SHELL_TIMEOUT_SECONDS, MIN_SHELL_TIMEOUT_SECONDS};
use gev_ai::exec::{
    self, CleanupStatus, DispatchId, ExecControl, ExecDialect, ExecOutcome, ExecScope, ExecutionId,
    NullSink, OutputLimits, PreparedExecRequest, ResolvedShell,
};
use gev_ai::profile::{load_profile_effective, Profile};
use gev_ai::schedule::validate_command;
use serde::{Deserialize, Serialize};

use super::super::{
    decode_environment_os, encode_environment_os, EncodedEnvironment, ProcessExecutor,
};
use crate::prepare::shell_scope;

pub(super) const OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ShellJob {
    command: String,
    cwd: String,
    executable: String,
    dialect: ExecDialect,
    environment: EncodedEnvironment,
    timeout_seconds: u64,
    authorizing_profile: Option<String>,
}

impl std::fmt::Debug for ShellJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellJob")
            .field("dialect", &self.dialect)
            .finish_non_exhaustive()
    }
}

impl ShellJob {
    pub(super) fn from_scope(
        command: String,
        scope: &ExecScope,
        config: &AiConfig,
        authorizing_profile: Option<String>,
    ) -> Self {
        Self {
            command,
            cwd: encode_environment_os(scope.base_cwd.as_os_str()),
            executable: encode_environment_os(scope.shell.executable.as_os_str()),
            dialect: scope.shell.dialect,
            environment: capture_job_environment(scope, config),
            timeout_seconds: config.shell_timeout_seconds,
            authorizing_profile,
        }
    }

    pub(super) fn direct(root: &Path, command: String) -> Result<Self, String> {
        let profile = profile(root, "default")?;
        let mut config = AiConfig::default();
        profile.apply_limits(&mut config);
        let names = shell_scope::job_credential_names(root, &config)?;
        let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
        let scope = shell_scope::pin_with_allowlist(
            cwd,
            std::env::vars_os().collect(),
            names,
            &config.api_key_env,
            &config.shell_env_allow,
        )?;
        Ok(Self::from_scope(command, &scope, &config, None))
    }

    pub(super) fn validate(&self) -> Result<(), &'static str> {
        validate_command(&self.command)?;
        if !(MIN_SHELL_TIMEOUT_SECONDS..=MAX_SHELL_TIMEOUT_SECONDS).contains(&self.timeout_seconds)
        {
            return Err("invalid shell timeout");
        }
        self.paths()?;
        Ok(())
    }

    fn paths(&self) -> Result<(PathBuf, PathBuf), &'static str> {
        let cwd = PathBuf::from(decode_environment_os(&self.cwd).map_err(|_| "invalid shell cwd")?);
        let exe = PathBuf::from(
            decode_environment_os(&self.executable).map_err(|_| "invalid shell executable")?,
        );
        if !cwd.is_absolute() || !exe.is_absolute() {
            return Err("shell cwd and executable must be absolute");
        }
        Ok((cwd, exe))
    }

    fn authorization(&self, root: &Path) -> Result<Profile, String> {
        authorized_job_profile(root, self.authorizing_profile.as_deref())
    }

    pub(super) fn prepare_to_store(&mut self, root: &Path) -> Result<(), String> {
        self.validate()?;
        let profile = self.authorization(root)?;
        filter_job_environment(
            root,
            profile.shell_env_allow.as_deref().unwrap_or(&[]),
            &mut self.environment,
        )
    }

    pub(super) fn execute(
        self,
        root: &Path,
        executor: &ProcessExecutor,
        control: ExecControl,
    ) -> RunResult {
        if self.authorizing_profile.is_some() {
            if let Err(error) = self.authorization(root) {
                return RunResult::failure("refused", &error);
            }
        }
        let (cwd, executable) = match self.paths() {
            Ok(paths) => paths,
            Err(error) => return RunResult::failure("spawn_failed", error),
        };
        if !cwd.is_dir() {
            return RunResult::failure(
                "spawn_failed",
                "the pinned working directory is unavailable",
            );
        }
        if !executable.is_file() {
            return RunResult::failure(
                "spawn_failed",
                "the pinned shell executable is unavailable",
            );
        }
        let env = match self.environment.decode() {
            Ok(env) => env,
            Err(()) => {
                return RunResult::failure(
                    "spawn_failed",
                    "the pinned shell environment is invalid",
                )
            }
        };
        let dispatch_id = DispatchId::mint();
        let result = executor.execute(
            PreparedExecRequest {
                execution_id: ExecutionId(dispatch_id.0),
                dispatch_id,
                command: self.command,
                shell: ResolvedShell {
                    dialect: self.dialect,
                    executable,
                },
                cwd,
                env,
                timeout: Duration::from_secs(self.timeout_seconds),
                timeout_clamped: false,
                // The shared collector reserves one quarter for the head.
                output_limits: OutputLimits::configured(OUTPUT_BYTES * 4 / 3 + 4, OUTPUT_BYTES * 2),
                spill: None,
            },
            control,
            std::sync::Arc::new(NullSink),
        );
        let mut output = result.output.text;
        let mut start = output.len().saturating_sub(OUTPUT_BYTES);
        while !output.is_char_boundary(start) {
            start += 1;
        }
        let truncated = start > 0 || result.output.omitted_bytes > 0;
        output.drain(..start);
        let outcome = result.outcome.as_str();
        let error = match (&result.outcome, &result.cleanup) {
            (_, cleanup) if *cleanup != CleanupStatus::Complete => {
                Some("shell process cleanup was incomplete")
            }
            (ExecOutcome::Exited(0), _) => None,
            (ExecOutcome::Exited(_), _) => Some("shell command exited unsuccessfully"),
            (ExecOutcome::TimedOut, _) => Some("shell command timed out"),
            (ExecOutcome::SpawnFailed(_), _) => Some("could not launch the pinned shell"),
            (ExecOutcome::Signalled(_), _) => Some("shell command was terminated by a signal"),
            (ExecOutcome::Cancelled, _) => Some("shell execution was stopped"),
            _ => Some("shell execution outcome is unknown"),
        };
        RunResult {
            outcome: outcome.into(),
            exit_code: result.outcome.exit_code(),
            output,
            truncated,
            error: error.map(str::to_owned),
            stop_repeat: result.cleanup != CleanupStatus::Complete || outcome == "uncertain",
            report_file: None,
        }
    }
}

pub(super) fn authorized_job_profile(
    root: &Path,
    submitting_profile: Option<&str>,
) -> Result<Profile, String> {
    let selected = profile(root, submitting_profile.unwrap_or("default"))?;
    if submitting_profile.is_some() && selected.shell_explicit && !selected.capabilities.shell {
        return Err("the submitting profile disables SHELL".into());
    }
    Ok(selected)
}

pub(super) fn capture_job_environment(scope: &ExecScope, config: &AiConfig) -> EncodedEnvironment {
    EncodedEnvironment::from_source(
        &scope.child_environment(Some(&config.api_key_env)),
        &config.shell_env_allow,
        &scope.credential_vars,
    )
}

pub(super) fn filter_job_environment(
    root: &Path,
    allowlist: &[String],
    environment: &mut EncodedEnvironment,
) -> Result<(), String> {
    let names = shell_scope::job_credential_names(root, &AiConfig::default())?;
    let env = environment
        .decode()
        .map_err(|_| "invalid shell environment")?;
    *environment =
        EncodedEnvironment::from_source(&exec::sanitize_environment(&env), allowlist, &names);
    Ok(())
}

fn profile(root: &Path, name: &str) -> Result<Profile, String> {
    load_profile_effective(&root.join("profiles"), name).map_err(|error| error.to_string())
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunResult {
    pub(super) outcome: String,
    pub(super) exit_code: Option<i32>,
    pub(super) output: String,
    pub(super) truncated: bool,
    pub(super) error: Option<String>,
    pub(super) stop_repeat: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) report_file: Option<String>,
}

impl RunResult {
    pub(super) fn complete() -> Self {
        Self {
            outcome: "completed".into(),
            exit_code: None,
            output: String::new(),
            truncated: false,
            error: None,
            stop_repeat: false,
            report_file: None,
        }
    }

    pub(super) fn failure(outcome: &str, reason: &str) -> Self {
        let mut error: String = reason
            .chars()
            .filter(|ch| !ch.is_control())
            .take(256)
            .collect();
        error.truncate(error.floor_char_boundary(256));
        if error.trim().is_empty() {
            error = outcome.into();
        }
        Self {
            outcome: outcome.into(),
            error: Some(error),
            stop_repeat: matches!(outcome, "refused" | "uncertain" | "provider_auth"),
            ..Self::complete()
        }
    }
}

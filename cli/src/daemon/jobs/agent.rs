use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gev_ai::ailog::{new_session_id, TargetInfo};
use gev_ai::context::HostPromptKind;
use gev_ai::exec::{env_names_equal, ExecDialect, ExecScope};
use gev_ai::persist::{transact_bytes, TransactOpts};
use gev_ai::profile::validate_profile_name;
use gev_ai::schedule::validate_prompt;
use gev_ai::session::{AnswerSink, Outcome};
use serde::{Deserialize, Serialize};

use super::super::{
    decode_environment_os, encode_environment_os, resolve_configuration, ConfigurationRefusal,
    EncodedEnvironment, ProcessExecutor,
};
use super::shell::{authorized_job_profile, filter_job_environment, RunResult};
use crate::prepare::shell_scope;
use crate::session_driver::{Driver, Event, LogSetting};
use crate::Selection;

pub(super) const REPORT_DIR: &str = "daemon-job-reports";

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AgentJob {
    prompt: String,
    profile: String,
    cwd: String,
    environment: EncodedEnvironment,
}

impl std::fmt::Debug for AgentJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentJob")
            .field("profile", &self.profile)
            .finish_non_exhaustive()
    }
}

impl AgentJob {
    pub(super) fn from_scope(
        prompt: String,
        scope: &ExecScope,
        config: &gev_ai::client::AiConfig,
    ) -> Self {
        Self {
            prompt,
            profile: config.profile_name.clone(),
            cwd: encode_environment_os(scope.base_cwd.as_os_str()),
            environment: EncodedEnvironment::from_source(
                &scope.child_environment(Some(&config.api_key_env)),
                &[],
                &scope.credential_vars,
            ),
        }
    }

    pub(super) fn validate(&self) -> Result<(), &'static str> {
        validate_prompt(&self.prompt)?;
        validate_profile_name(&self.profile).map_err(|_| "invalid agent profile name")?;
        self.cwd()?;
        Ok(())
    }

    fn cwd(&self) -> Result<PathBuf, &'static str> {
        let cwd = PathBuf::from(decode_environment_os(&self.cwd).map_err(|_| "invalid agent cwd")?);
        if !cwd.is_absolute() {
            return Err("agent cwd must be absolute");
        }
        Ok(cwd)
    }

    pub(super) fn prepare_to_store(&mut self, root: &Path) -> Result<(), String> {
        self.validate()?;
        authorized_job_profile(root, Some(&self.profile))?;
        filter_job_environment(root, &[], &mut self.environment)
    }

    pub(super) fn execute(self, root: &Path, executor: &ProcessExecutor, id: &str) -> RunResult {
        let (mut result, answer) = match self.run_turn(root, executor, id) {
            Ok(answer) => (RunResult::complete(), Some(answer)),
            Err(failure) => (failure, None),
        };
        let report = Report {
            job_id: id,
            outcome: &result.outcome,
            answer: answer.as_deref(),
            error: result.error.as_deref(),
        };
        match report.write(root) {
            Ok(file) => {
                result.report_file = Some(file);
                result
            }
            Err(error) => {
                eprintln!("gev: job {id}: could not write agent report: {error}");
                if result.error.is_some() {
                    result
                } else {
                    RunResult::failure("report_failed", "could not write the agent job report")
                }
            }
        }
    }

    fn run_turn(
        self,
        root: &Path,
        executor: &ProcessExecutor,
        id: &str,
    ) -> Result<String, RunResult> {
        let refusal = |reason: &str| RunResult::failure("refused", reason);
        let cwd = self.cwd().map_err(refusal)?;
        let selection = Selection {
            profile: Some(self.profile),
            ..Selection::default()
        };
        let config = resolve_configuration(root, &selection).map_err(|error| match error {
            ConfigurationRefusal::ProviderAuth => RunResult::failure(
                "provider_auth",
                "provider authentication requires a keyless daemon provider",
            ),
            ConfigurationRefusal::Configuration(reason) => refusal(&reason),
        })?;
        if !config.capabilities.shell {
            return Err(refusal("the submitting profile disables SHELL"));
        }

        if !cwd.is_dir() {
            return Err(refusal("the pinned working directory is unavailable"));
        }
        let mut env = self
            .environment
            .decode()
            .map_err(|_| refusal("invalid agent shell environment"))?;
        let gev =
            std::env::current_exe().map_err(|_| refusal("the gev executable is unavailable"))?;
        for (name, value) in [
            (gev_ai::paths::CONFIG_DIR_ENV, root.as_os_str()),
            ("GEV_JOB_ID", OsStr::new(id)),
            ("GEV_JOB_GEV", gev.as_os_str()),
        ] {
            let name = OsStr::new(name);
            env.retain(|(existing, _)| !env_names_equal(existing, name));
            env.push((OsString::from(name), value.to_owned()));
        }
        let names =
            shell_scope::job_credential_names(root, &config).map_err(|reason| refusal(&reason))?;
        let scope = shell_scope::pin_with_allowlist(cwd, env, names, &config.api_key_env, &[])
            .map_err(refusal)?;
        let gev = match scope.shell.dialect {
            ExecDialect::PowerShell7 => "& $env:GEV_JOB_GEV",
            ExecDialect::Bash | ExecDialect::Sh => r#""$GEV_JOB_GEV""#,
        };
        let host_prompt = format!(
            "You are running scheduled gev job {id}. If this is a repeating job and its task is complete, use the shell to run `{gev} jobs cancel {id}` to stop future runs. If the prompt requests a desktop notification, use `{gev} notify <title> <body>`."
        );
        let mut driver = Driver::new(config, None, &host_prompt, HostPromptKind::Cli);
        driver
            .attach_exec_scope(scope)
            .map_err(|_| refusal("could not attach the agent shell scope"))?;
        driver
            .attach_shell_executor(Arc::clone(executor))
            .map_err(|_| refusal("could not attach the agent shell executor"))?;

        let mut answer = AnswerSink::new();
        let mut error = None;
        driver.drive_daemon_shell(
            &self.prompt,
            self.prompt.clone(),
            &TargetInfo {
                kind: "scheduled job",
                ranges: Vec::new(),
                breadcrumb: String::new(),
            },
            &LogSetting::Off,
            || false,
            |event| {
                match event {
                    Event::Engine(Outcome::Disconnected) => {
                        error = Some(RunResult::failure("failed", "the provider disconnected"));
                    }
                    Event::Engine(outcome) => answer.apply(&outcome),
                    Event::Failed(reason) => error = Some(refusal(&reason)),
                    Event::TimedOut => {
                        error = Some(RunResult::failure("timed_out", "the agent turn timed out"));
                    }
                    Event::Cancelled => {
                        error = Some(RunResult::failure(
                            "cancelled",
                            "the agent turn was cancelled",
                        ));
                    }
                    _ => {}
                }
                true
            },
            |_| {},
        );
        driver.wait_for_worker();
        if let Some(error) = error {
            return Err(error);
        }
        answer.committed().map(str::to_owned).ok_or_else(|| {
            let reason = answer
                .notices()
                .last()
                .map(String::as_str)
                .unwrap_or("the agent turn ended without an answer");
            RunResult::failure("failed", reason)
        })
    }
}

#[derive(Serialize)]
struct Report<'a> {
    job_id: &'a str,
    outcome: &'a str,
    answer: Option<&'a str>,
    error: Option<&'a str>,
}

impl Report<'_> {
    fn write(&self, root: &Path) -> Result<String, String> {
        let dir = root.join(REPORT_DIR);
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        if std::fs::symlink_metadata(&dir)
            .map_err(|error| error.to_string())?
            .is_symlink()
        {
            return Err("the report directory is a symlink".into());
        }
        let file = format!("{}.json", new_session_id());
        let opts = TransactOpts::default();
        #[cfg(unix)]
        let opts = opts.with_mode(0o600);
        transact_bytes(&dir.join(&file), &opts, |_| {
            serde_json::to_vec_pretty(self).map(Some)
        })
        .map_err(|error| error.to_string())?;
        Ok(file)
    }
}

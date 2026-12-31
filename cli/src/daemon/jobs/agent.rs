use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gev_ai::ailog::{new_session_id, TargetInfo};
use gev_ai::client::{
    resolve_key_live, AiConfig, AuthMethod, ContextManagement, IntelligentToolResultTrim,
    KeyResolution,
};
use gev_ai::context::HostPromptKind;
use gev_ai::exec::{env_names_equal, ExecDialect, ExecScope};
use gev_ai::persist::{transact_bytes, TransactOpts};
use gev_ai::profile::validate_profile_name;
use gev_ai::schedule::validate_prompt;
use gev_ai::session::state::PersistedJobMeta;
use gev_ai::session::{AnswerSink, Outcome};
use gev_ai::usage::UsageSums;
use serde::{Deserialize, Serialize};

use super::super::{
    decode_environment_os, encode_environment_os, resolve_configuration, EncodedEnvironment,
    ProcessExecutor,
};
use super::shell::{
    authorized_job_profile, filter_job_environment, run_state_for, RunResult, RunState,
    UsageRecord,
};
use crate::prepare::shell_scope;
use crate::recording::Setting;
use crate::session_driver::{Driver, Event};
use crate::setup::{install_store, key_resolution_text};
use crate::{Selection, Store};

pub(super) const REPORT_DIR: &str = "daemon-job-reports";

pub(super) struct AgentRun {
    pub(super) job_id: String,
    pub(super) run_number: u64,
    pub(super) session_id: String,
    pub(super) trigger: String,
    pub(super) origin_session_id: Option<String>,
}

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

    fn cwd_text(&self) -> String {
        decode_environment_os(&self.cwd)
            .map(|value| PathBuf::from(value).to_string_lossy().into_owned())
            .unwrap_or_else(|_| self.cwd.clone())
    }

    pub(super) fn prepare_to_store(&mut self, root: &Path) -> Result<(), String> {
        self.validate()?;
        authorized_job_profile(root, Some(&self.profile))?;
        filter_job_environment(root, &[], &mut self.environment)
    }

    pub(super) fn execute(
        self,
        root: &Path,
        executor: &ProcessExecutor,
        run: AgentRun,
        bounded_runs: bool,
    ) -> RunResult {
        self.run_turn(root, executor, run, bounded_runs)
    }

    fn run_turn(
        &self,
        root: &Path,
        executor: &ProcessExecutor,
        run: AgentRun,
        bounded_runs: bool,
    ) -> RunResult {
        let refusal = |reason: &str| RunResult::failure("refused", reason);
        let cwd_result = self.cwd();
        let cwd_text = self.cwd_text();
        let selection = Selection {
            profile: Some(self.profile.clone()),
            ..Selection::default()
        };
        let (mut config, keys_enabled) = match resolve_configuration(root, &selection) {
            Ok(resolved) => resolved,
            Err(reason) => {
                let mut result = refusal(&reason);
                result.session_id = Some(run.session_id.clone());
                result.run_number = Some(run.run_number);
                result.recording_incomplete = true;
                result.recording_error =
                    Some("the job session could not start without a resolved configuration".into());
                self.write_report(root, &run, &mut result, None);
                return result;
            }
        };

        let store_result = if !config.capabilities.shell {
            Err(refusal("the submitting profile disables SHELL"))
        } else {
            provider_store(root, &config, keys_enabled, bounded_runs)
        };
        let keyed = matches!(&store_result, Ok(Some(_)));
        if keyed {
            // Provider output can echo credentials. Keep unredacted
            // intermediate turn content out of local artifacts.
            config.context_management = ContextManagement::Off;
            config.intelligent_tool_result_trim = IntelligentToolResultTrim::Off;
        }
        let store = store_result.as_ref().ok().and_then(Clone::clone);

        let setting = Setting::resolve(
            &config,
            HostPromptKind::Cli,
            true,
            false,
            config.log_dir.as_deref(),
            &crate::env_get,
        );
        let meta = PersistedJobMeta {
            job_id: Some(run.job_id.clone()),
            run_number: Some(run.run_number),
            trigger: Some(run.trigger.clone()),
            profile: Some(config.profile_name.clone()),
            cwd: Some(cwd_text.clone()),
            origin_session_id: run.origin_session_id.clone(),
            run_state: Some(RunState::Running.as_str().to_string()),
            recording_error: None,
            incomplete: true,
        };
        let mut extra = serde_json::json!({
            "job_id": run.job_id,
            "run_number": run.run_number,
            "trigger": run.trigger,
            "profile": config.profile_name,
            "cwd": cwd_text,
        });
        if let Some(origin) = &run.origin_session_id {
            extra["origin_session_id"] = origin.clone().into();
        }
        let mut driver = Driver::new_embedded_with_id(
            config.clone(),
            store,
            "",
            run.session_id.clone(),
            HostPromptKind::Cli,
            setting,
        );
        driver.set_job_metadata(meta);
        driver.set_recording_extra(extra);

        let mut recording_error: Option<String> = None;
        let attached = match driver.attach_recording_required(None) {
            Ok(()) => true,
            Err(error) => {
                push_recording_error(&mut recording_error, error);
                false
            }
        };
        if attached {
            if let Err(error) = driver.save_session_state() {
                push_recording_error(&mut recording_error, error);
            }
        }

        let mut setup_failure = match store_result {
            Err(failure) => Some(failure),
            Ok(_) => None,
        };
        let cwd = match cwd_result {
            Ok(cwd) if cwd.is_dir() => Some(cwd),
            Ok(_) => {
                if setup_failure.is_none() {
                    setup_failure = Some(refusal("the pinned working directory is unavailable"));
                }
                None
            }
            Err(reason) => {
                if setup_failure.is_none() {
                    setup_failure = Some(refusal(reason));
                }
                None
            }
        };

        let mut answer = None;
        let mut usage = UsageSums::default();
        let mut result = if let Some(failure) = setup_failure {
            failure
        } else {
            match self.drive_turn(
                &mut driver,
                root,
                executor,
                &config,
                cwd.expect("validated working directory"),
                &run,
                keyed,
                &mut usage,
            ) {
                Ok(text) => {
                    answer = Some(text);
                    RunResult::complete()
                }
                Err(failure) => failure,
            }
        };
        result.session_id = Some(run.session_id.clone());
        result.run_number = Some(run.run_number);
        result.usage = UsageRecord::from_sums(&usage);

        self.write_report(root, &run, &mut result, answer.as_deref());

        let final_io = driver.finish_recording(None, None, crate::diagnostics::FlushWindow(std::time::Instant::now()));
        if let Some(error) = final_io.recording_error {
            push_recording_error(&mut recording_error, error);
        }
        result.recording_incomplete = recording_error.is_some()
            || matches!(
                result.outcome.as_str(),
                "interrupted" | "uncertain" | "incomplete"
            );
        result.recording_error = recording_error.clone();

        let mut save_result = Ok(());
        if attached {
            let run_state = run_state_for(&result);
            driver.set_job_run_state(
                run_state.as_str(),
                result.recording_incomplete,
                recording_error.clone(),
            );
            save_result = driver.save_session_state();
        }
        if let Err(error) = save_result {
            push_recording_error(&mut recording_error, error);
            result.recording_incomplete = true;
            result.recording_error = recording_error.clone();
            if attached {
                let run_state = run_state_for(&result);
                driver.set_job_run_state(
                    run_state.as_str(),
                    true,
                    recording_error.clone(),
                );
                let _ = driver.save_session_state();
            }
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn drive_turn(
        &self,
        driver: &mut Driver,
        root: &Path,
        executor: &ProcessExecutor,
        config: &AiConfig,
        cwd: PathBuf,
        run: &AgentRun,
        keyed: bool,
        usage: &mut UsageSums,
    ) -> Result<String, RunResult> {
        let refusal = |reason: &str| RunResult::failure("refused", reason);
        let mut env = self
            .environment
            .decode()
            .map_err(|_| refusal("invalid agent shell environment"))?;
        let gev =
            std::env::current_exe().map_err(|_| refusal("the gev executable is unavailable"))?;
        for (name, value) in [
            (gev_ai::paths::CONFIG_DIR_ENV, root.as_os_str()),
            ("GEV_JOB_ID", OsStr::new(&run.job_id)),
            ("GEV_JOB_GEV", gev.as_os_str()),
        ] {
            let name = OsStr::new(name);
            env.retain(|(existing, _)| !env_names_equal(existing, name));
            env.push((OsString::from(name), value.to_owned()));
        }
        let names =
            shell_scope::job_credential_names(root, config).map_err(|reason| refusal(&reason))?;
        let scope = shell_scope::pin_with_allowlist(cwd, env, names, &config.api_key_env, &[])
            .map_err(refusal)?;
        let gev = match scope.shell.dialect {
            ExecDialect::PowerShell7 => "& $env:GEV_JOB_GEV",
            ExecDialect::Bash | ExecDialect::Sh => r#""$GEV_JOB_GEV""#,
        };
        let host_prompt = format!(
            "You are running scheduled gev job {}. If this is a repeating job and its task is complete, use the shell to run `{gev} jobs cancel {}` to stop future runs. If the prompt requests a desktop notification, use `{gev} notify <title> <body>`.",
            run.job_id, run.job_id
        );
        driver.set_host_prompt(host_prompt, HostPromptKind::Cli);
        if keyed {
            driver.protect_shell_credentials();
        }
        driver
            .attach_exec_scope(scope)
            .map_err(|_| refusal("could not attach the agent shell scope"))?;
        driver
            .attach_shell_executor(Arc::clone(executor))
            .map_err(|_| refusal("could not attach the agent shell executor"))?;

        let mut answer = AnswerSink::new();
        let mut error = None;
        driver.drive_recorded_shell(
            &self.prompt,
            self.prompt.clone(),
            &TargetInfo {
                kind: "scheduled job",
                ranges: Vec::new(),
                breadcrumb: String::new(),
            },
            || false,
            |event| {
                match event {
                    Event::Engine(Outcome::Disconnected) => {
                        error = Some(RunResult::failure("failed", "the provider disconnected"));
                    }
                    Event::Engine(Outcome::AnswerCompleted {
                        usage: round_usage,
                        disposition,
                    }) => {
                        if let Some(round_usage) = &round_usage {
                            let raw = match &round_usage.raw {
                                Some(raw) => raw.clone(),
                                None => serde_json::json!({
                                    "prompt_tokens": round_usage.prompt_tokens,
                                    "completion_tokens": round_usage.completion_tokens,
                                    "cost": round_usage.cost,
                                    "raw_omitted": true,
                                }),
                            };
                            usage.add(&raw);
                        }
                        answer.apply(&Outcome::AnswerCompleted {
                            usage: round_usage,
                            disposition,
                        });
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
        answer
            .committed()
            .map(|text| driver.redact_provider_credentials(text))
            .ok_or_else(|| {
                let reason = answer
                    .notices()
                    .last()
                    .map(String::as_str)
                    .unwrap_or("the agent turn ended without an answer");
                RunResult::failure("failed", reason)
            })
    }

    fn write_report(
        &self,
        root: &Path,
        run: &AgentRun,
        result: &mut RunResult,
        answer: Option<&str>,
    ) {
        let report = Report {
            job_id: &run.job_id,
            session_id: &run.session_id,
            outcome: &result.outcome,
            answer,
            error: result.error.as_deref(),
        };
        match report.write(root) {
            Ok(file) => result.report_file = Some(file),
            Err(error) => {
                eprintln!("gev: job {}: could not write agent report: {error}", run.job_id);
                result.report_file = None;
                if result.error.is_none() {
                    let session_id = result.session_id.clone();
                    let run_number = result.run_number;
                    let usage = result.usage.clone();
                    *result = RunResult::failure("report_failed", "could not write the agent job report");
                    result.session_id = session_id;
                    result.run_number = run_number;
                    result.usage = usage;
                }
            }
        }
    }
}

fn push_recording_error(slot: &mut Option<String>, error: String) {
    match slot {
        Some(existing) if !existing.contains(&error) => {
            existing.push_str("; ");
            existing.push_str(&error);
        }
        Some(_) => {}
        None => *slot = Some(error),
    }
}

fn provider_store(
    root: &Path,
    config: &AiConfig,
    keys_enabled: bool,
    bounded_runs: bool,
) -> Result<Option<Store>, RunResult> {
    let refused = |reason: &str| RunResult::failure("provider_auth", reason);
    match config.auth {
        AuthMethod::None => return Ok(None),
        AuthMethod::Env => {
            return Err(refused("environment-variable providers are unavailable to daemon agent jobs; use a stored credential"));
        }
        AuthMethod::Stored if !keys_enabled => return Err(refused("daemon_provider_keys is off")),
        AuthMethod::Stored if !bounded_runs => {
            return Err(refused(
                "stored provider keys require an interval with an explicit max_runs",
            ));
        }
        AuthMethod::Stored => {}
    }

    let store = install_store(&root.join("ai.toml"))
        .map_err(|_| refused("the credential store policy could not be loaded"))?
        .ok_or_else(|| refused("no credential store is configured"))?;
    match resolve_key_live(config, Some(store.as_ref())) {
        KeyResolution::Key(_) => Ok(Some(store)),
        outcome => Err(refused(&key_resolution_text(outcome))),
    }
}

#[derive(Serialize)]
struct Report<'a> {
    job_id: &'a str,
    session_id: &'a str,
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

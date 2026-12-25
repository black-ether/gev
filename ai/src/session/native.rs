use std::collections::HashSet;
use std::path::{Component, Path};

use super::*;
use crate::client::{
    build_native_request_body, CallArgumentError, CompletedResponse, NativeCall,
    ShellToolArguments, ToolResult, ToolResultError,
};

/// Bound the provider context independently of invocation counts and the input warning.
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;

pub(super) struct Outbound {
    pub(super) typed: serde_json::Value,
    pub(super) body: Vec<u8>,
    pub(super) invalid_arguments: bool,
}

pub(super) struct ReplayRoute {
    endpoint: String,
    model: String,
}

impl ReplayRoute {
    pub(super) fn matches(&self, cfg: &AiConfig) -> bool {
        self.endpoint == cfg.base_url && self.model == cfg.model
    }
}

struct Slot {
    invocation: InvocationId,
    execution: ExecutionId,
}

pub(super) struct PendingBatch {
    origin: RequestOrigin,
    assistant: Message,
    slots: Vec<Slot>,
    results: Vec<ToolResult>,
    live: bool,
    custody_blocked: bool,
}

impl PendingBatch {
    fn calls(&self) -> &[NativeCall] {
        let Message::Assistant { calls, .. } = &self.assistant else {
            unreachable!("a native batch always starts with its assistant message");
        };
        calls
    }

    pub(super) fn drained(&self) -> bool {
        self.results.len() == self.slots.len()
    }

    pub(super) fn live_invocation(&self) -> Option<InvocationId> {
        self.live.then(|| self.slots[self.results.len()].invocation)
    }
}

impl Session {
    pub(super) fn build_outbound<'a>(
        &'a self,
        cfg: &AiConfig,
        advertised: bool,
        tail: impl IntoIterator<Item = &'a Message>,
    ) -> Result<Outbound, Refusal> {
        let limits = OutputLimits::configured(
            cfg.max_inline_output_bytes,
            cfg.max_inline_output_lines,
        );
        let mut messages = vec![Message::system(self.turn_system(cfg))];
        messages.extend(self.history.iter().chain(tail).cloned().map(|mut message| {
            if let Message::ToolResults(results) = &mut message {
                for result in results {
                    result.bounded_text = bounded_result(
                        std::mem::take(&mut result.bounded_text),
                        &self.secrets,
                        limits,
                    );
                }
            }
            message
        }));
        let invalid_arguments = messages.iter().any(|message| {
            matches!(message, Message::Assistant { calls, .. }
                if calls.iter().any(|call| call.decoded_arguments.is_err()))
        });
        let shell = if advertised {
            let scope = self.exec_scope.as_ref();
            let dialect = scope
                .map(|scope| scope.shell.dialect.as_str())
                .unwrap_or(if cfg!(windows) { "powershell7" } else { "bash" });
            let cwd = scope
                .map(|scope| scope.base_cwd.clone())
                .unwrap_or_else(|| self.start_cwd.clone());
            Some((dialect.to_string(), self.secrets.redact(&cwd.to_string_lossy()).0))
        } else {
            if messages.iter().any(|message| match message {
                Message::Assistant { calls, .. } => !calls.is_empty(),
                Message::ToolResults(_) => true,
                _ => false,
            }) {
                return Err(Refusal::ReplayRequiresReset);
            }
            None
        };
        let typed = build_native_request_body(
            cfg,
            &messages,
            shell
                .as_ref()
                .map(|(dialect, cwd)| (dialect.as_str(), cwd.as_str())),
        );
        let body = serde_json::to_vec(&typed).expect("request is representable as JSON");
        if body.len() > MAX_REQUEST_BYTES {
            return Err(Refusal::ContextTooLarge);
        }
        Ok(Outbound {
            typed,
            body,
            invalid_arguments,
        })
    }

    pub(super) fn pin_replay_route(&mut self) {
        if let Some(cfg) = &self.turn_config {
            self.replay_route.get_or_insert_with(|| ReplayRoute {
                endpoint: cfg.base_url.clone(),
                model: cfg.model.clone(),
            });
        }
    }

    pub(super) fn accept_native_response(
        &mut self,
        response: CompletedResponse,
        outcomes: &mut Vec<Outcome>,
    ) -> PollEnd {
        if !self.shell_advertised {
            return self.native_error(
                "unsolicited native completion on a tool-free request",
                outcomes,
            );
        }
        if response.calls.is_empty() {
            if response.finish_reason.is_none()
                && response.text.is_empty()
                && response.reasoning.is_empty()
            {
                return self.native_error(
                    "invalid tool-turn response: missing finish_reason",
                    outcomes,
                );
            }
            return self.finish_done(response.usage, response.reasoning_replay, outcomes);
        }
        let mut ids = HashSet::new();
        let valid = response.finish_reason.as_deref() == Some("tool_calls")
            && response.calls.iter().enumerate().all(|(ordinal, call)| {
                call.ordinal == ordinal
                    && !call.provider_call_id.is_empty()
                    && ids.insert(&call.provider_call_id)
            })
            && response
                .calls
                .windows(2)
                .all(|pair| pair[0].provider_index < pair[1].provider_index);
        if !valid {
            return self.native_error("invalid native tool batch identities or order", outcomes);
        }
        self.cur_answer.clear();
        self.cur_reasoning.clear();
        self.cancel = None;
        let origin = self.request_origin();
        let slots = response
            .calls
            .iter()
            .map(|call| {
                self.invocation_seq += 1;
                let slot = Slot {
                    invocation: InvocationId(self.invocation_seq),
                    execution: self.next_execution_id(),
                };
                if let Some(log) = &self.log {
                    log.native_activity(
                        origin.turn,
                        "native_invocation",
                        &serde_json::json!({
                            "turn_id": origin.turn,
                            "request_id": origin.request,
                            "ordinal": call.ordinal,
                            "provider_index": call.provider_index,
                            "provider_call_id": call.provider_call_id,
                            "invocation_id": slot.invocation,
                            "execution_id": slot.execution.0,
                        }),
                    );
                }
                slot
            })
            .collect();
        self.pending_batch = Some(PendingBatch {
            origin,
            assistant: Message::assistant(
                Some(response.text),
                response.reasoning_replay,
                response.calls,
            ),
            slots,
            results: Vec::new(),
            live: false,
            custody_blocked: false,
        });
        outcomes.push(Outcome::AnswerCompleted {
            usage: response.usage,
            disposition: AnswerDisposition::ToolBatch,
        });
        self.advance_native_batch(outcomes)
    }

    pub(super) fn advance_native_batch(&mut self, outcomes: &mut Vec<Outcome>) -> PollEnd {
        while let Some(batch) = &self.pending_batch {
            let next = batch.results.len();
            if next == batch.slots.len() {
                return self.commit_native_batch(outcomes);
            }
            let Slot {
                execution,
                invocation,
            } = batch.slots[next];
            let args = batch.calls()[next].decoded_arguments.clone();
            let custody_blocked = batch.custody_blocked || self.execution_active();
            let prepared = if custody_blocked {
                self.pending_batch.as_mut().unwrap().custody_blocked = true;
                Err((
                    ToolResultError::Custody,
                    "another execution or its cleanup is still active".into(),
                ))
            } else {
                match args {
                    Ok(args) => self
                        .prepare_native_execution(execution, args)
                        .map_err(|reason| (ToolResultError::Preparation, reason)),
                    Err(error) => {
                        let kind = match &error {
                            CallArgumentError::InvalidArguments(_) => {
                                ToolResultError::InvalidArguments
                            }
                            CallArgumentError::UnknownTool(_) => ToolResultError::UnknownTool,
                        };
                        Err((kind, error.to_string()))
                    }
                }
            };
            let (error, refusal) = match prepared {
                Ok((request, executor)) => {
                    self.pending_batch.as_mut().unwrap().live = true;
                    match self.start_execution(request, executor) {
                        Ok(()) => return PollEnd::Running,
                        Err(reason) => {
                            self.pending_batch.as_mut().unwrap().live = false;
                            (ToolResultError::Admission, reason.to_string())
                        }
                    }
                }
                Err(refusal) => refusal,
            };
            let reason = self.diagnostic_field(&refusal, 1024).text;
            let text = format!("[gev shell: execution refused — {reason}; nothing ran]");
            let origin = self.pending_batch.as_ref().unwrap().origin.clone();
            if let Some(log) = &self.log {
                log.refusal(
                    ailog::ExecutionAttemptRecord {
                        turn_id: origin.turn,
                        execution_id: execution.0,
                        disposition: "refused".into(),
                        reason: reason.clone(),
                    },
                    origin.request,
                    invocation,
                );
            }
            outcomes.push(Outcome::ExecutionRefused {
                execution_id: execution,
                reason,
            });
            self.record_slot(
                ToolStatus::Refused,
                Some(error),
                text,
                None,
                ArtifactStatus::None,
                Some(outcomes),
            );
        }
        PollEnd::Finished
    }

    fn prepare_native_execution(
        &mut self,
        execution_id: ExecutionId,
        args: ShellToolArguments,
    ) -> Result<(PreparedExecRequest, Arc<dyn ShellExecutor>), String> {
        let executor = self.executor.clone().ok_or("no shell executor attached")?;
        if self.exec_scope.is_none() {
            let scope = self.resolve_default_scope()?;
            self.exec_scope = Some(scope);
        }
        let scope = self.exec_scope.as_ref().expect("scope resolved above");
        let raw_cwd = Path::new(args.cwd.as_deref().unwrap_or_default());
        if matches!(raw_cwd.components().next(), Some(Component::Prefix(_)))
            && !raw_cwd.is_absolute()
        {
            return Err("working directory must not be drive-relative".into());
        }
        let cwd = exec::resolve_lexical_path(&scope.base_cwd, raw_cwd);
        if !cwd.is_absolute() || !cwd.is_dir() {
            return Err("working directory does not exist or is not a directory".into());
        }
        let timeout = args.timeout_s.unwrap_or(exec::DEFAULT_SHELL_TIMEOUT_S);
        let env = scope.child_environment(
            self.turn_config
                .as_ref()
                .map(|cfg| cfg.api_key_env.as_str()),
        );
        let (snapshot, revision) = self.secrets.snapshot_with_revision();
        let limits = OutputLimits::configured(
            self.turn_config
                .as_ref()
                .map(|cfg| cfg.max_inline_output_bytes)
                .unwrap_or(crate::client::DEFAULT_MAX_INLINE_OUTPUT_BYTES),
            self.turn_config
                .as_ref()
                .map(|cfg| cfg.max_inline_output_lines)
                .unwrap_or(crate::client::DEFAULT_MAX_INLINE_OUTPUT_LINES),
        );
        let spill = self.spool.handle_for(execution_id);
        let secrets = exec::terminal::expanded_secret_keys(&snapshot, limits.max_bytes);
        Ok((
            PreparedExecRequest {
                execution_id,
                dispatch_id: DispatchId::mint(),
                command: args.command,
                shell: scope.shell.clone(),
                cwd,
                env,
                timeout: Duration::from_secs(timeout.min(exec::MAX_SHELL_TIMEOUT_S)),
                timeout_clamped: timeout > exec::MAX_SHELL_TIMEOUT_S,
                output_limits: limits,
                redaction: RedactionConfig::with_revision(secrets, revision).with_spill(spill),
            },
            executor,
        ))
    }

    fn resolve_default_scope(&self) -> Result<ExecScope, String> {
        let cwd = self.start_cwd.clone();
        if !cwd.is_absolute() || !cwd.is_dir() {
            return Err("the invocation directory is unavailable".into());
        }
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut source: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        #[cfg(windows)]
        source.retain(|(name, _)| !is_windows_pseudo_name(name));
        let names: Vec<OsString> = self
            .turn_config
            .as_ref()
            .map(|cfg| cfg.api_key_env.trim())
            .filter(|name| !name.is_empty())
            .map(OsString::from)
            .into_iter()
            .collect();
        #[cfg(any(windows, unix))]
        let discovered = {
            #[cfg(unix)]
            use crate::exec::unix_shell::{prepare_shell_and_env, ShellSelection};
            #[cfg(windows)]
            use crate::exec::windows_shell::{prepare_shell_and_env, ShellSelection};
            prepare_shell_and_env(
                ShellSelection::Auto,
                &source,
                &names,
                crate::exec::DETERMINISTIC_ENV_ADDITIONS,
            )
            .map_err(|_| "no supported shell could be resolved".to_string())?
        };
        #[cfg(not(any(windows, unix)))]
        return Err("this platform has no shell executor".into());
        #[cfg(any(windows, unix))]
        {
            let mut scope = ExecScope::new(cwd, discovered.shell, source);
            scope.credential_vars = names;
            Ok(scope)
        }
    }

    pub(super) fn settle_live_slot(
        &mut self,
        execution: ExecutionId,
        status: ToolStatus,
        text: String,
        artifact: Option<ArtifactReference>,
        artifact_status: ArtifactStatus,
        outcomes: &mut Vec<Outcome>,
    ) {
        let custody_blocked = self.execution_active();
        let Some(batch) = self.pending_batch.as_mut() else {
            return;
        };
        if !batch.live || batch.slots[batch.results.len()].execution != execution {
            return;
        }
        batch.live = false;
        batch.custody_blocked |= custody_blocked;
        let error = (status == ToolStatus::Failed).then_some(ToolResultError::Execution);
        self.record_slot(
            status,
            error,
            text,
            artifact,
            artifact_status,
            Some(outcomes),
        );
    }

    fn record_slot(
        &mut self,
        status: ToolStatus,
        error: Option<ToolResultError>,
        text: String,
        artifact: Option<ArtifactReference>,
        artifact_status: ArtifactStatus,
        outcomes: Option<&mut Vec<Outcome>>,
    ) {
        let limits = self
            .turn_config
            .as_ref()
            .map(|cfg| OutputLimits::configured(cfg.max_inline_output_bytes, cfg.max_inline_output_lines))
            .unwrap_or_default();
        let text = bounded_result(text, &self.secrets, limits);
        let batch = self.pending_batch.as_mut().expect("active batch");
        let next = batch.results.len();
        let slot = &batch.slots[next];
        let call = &batch.calls()[next];
        let result = ToolResult {
            invocation_id: slot.invocation,
            provider_call_id: call.provider_call_id.clone(),
            status,
            bounded_text: text,
            error,
            artifact,
        };
        if let Some(log) = &self.log {
            let mut payload = serde_json::json!({
                "turn_id": batch.origin.turn,
                "request_id": batch.origin.request,
                "ordinal": call.ordinal,
                "provider_index": call.provider_index,
                "provider_call_id": result.provider_call_id,
                "invocation_id": result.invocation_id,
                "execution_id": slot.execution.0,
                "status": status,
                "error_kind": error,
                "artifact_status": artifact_status.as_str(),
            });
            if let Some(artifact) = &result.artifact {
                payload["artifact"] = serde_json::json!(artifact);
            }
            log.native_activity(batch.origin.turn, "native_result", &payload);
        }
        if let Some(outcomes) = outcomes {
            outcomes.push(Outcome::NativeToolSettled {
                invocation_id: result.invocation_id,
                execution_id: slot.execution,
                status,
            });
        }
        batch.results.push(result);
    }

    pub(super) fn cancel_native_batch(&mut self) {
        let Some(batch) = &self.pending_batch else {
            return;
        };
        let live = batch.live;
        let remaining = batch.slots.len() - batch.results.len();
        let executions: Vec<ExecutionId> =
            batch.slots.iter().map(|slot| slot.execution).collect();
        for execution_id in executions {
            self.spool.cancel_execution(execution_id);
        }
        for index in 0..remaining {
            let (status, detail) = if index == 0 && live {
                (ToolStatus::Cancelled, "[gev shell: invocation cancelled]")
            } else {
                (
                    ToolStatus::Skipped,
                    "[gev shell: invocation skipped after cancellation]",
                )
            };
            self.record_slot(
                status,
                None,
                detail.into(),
                None,
                ArtifactStatus::OmittedCancelled,
                None,
            );
        }
        let batch = self.pending_batch.take().unwrap();
        self.record_batch(&batch.origin, batch.slots.len(), "cancelled");
    }

    fn commit_native_batch(&mut self, outcomes: &mut Vec<Outcome>) -> PollEnd {
        let batch = self.pending_batch.take().expect("drained batch");
        let results = Message::tool_results(batch.results);
        let cfg = self.turn_config.as_ref().expect("committed turn");
        let first_result = self
            .history
            .iter()
            .map(|message| match message {
                Message::ToolResults(results) => results.len(),
                _ => 1,
            })
            .sum::<usize>()
            + 2; // System prefix and this batch's assistant message.
        let key = match self.resolve_request_key(cfg) {
            KeyResolution::Key(value) => {
                self.secrets.add(Some(&value));
                Ok(Some(value))
            }
            KeyResolution::NoKey => Ok(None),
            outcome => Err(refusal_for(&outcome)),
        };
        let outbound = self.build_outbound(cfg, true, [&batch.assistant, &results]);
        let Ok(outbound) = outbound else {
            self.replay_blocked = true;
            self.record_batch(&batch.origin, batch.slots.len(), "context_limit");
            return self.native_error(
                "native tool exchange exceeds the request context bound",
                outcomes,
            );
        };
        self.record_batch(&batch.origin, batch.slots.len(), "committed");
        self.pin_replay_route();
        let Message::ToolResults(results_slice) = &results else {
            unreachable!()
        };
        let consumes: Vec<_> = results_slice
            .iter()
            .enumerate()
            .map(|(index, result)| ailog::ToolConsumption {
                origin_turn: batch.origin.turn,
                origin_request: batch.origin.request,
                invocation_id: result.invocation_id,
                provider_call_id: result.provider_call_id.clone(),
                message_index: first_result + index,
            })
            .collect();
        self.history.extend([batch.assistant, results]);
        match key {
            Ok(key) => {
                self.dispatch_with(key, outbound, &consumes);
                PollEnd::Redispatched
            }
            Err(refusal) => self.native_error(&mid_turn_refusal_text(refusal), outcomes),
        }
    }

    fn record_batch(&self, origin: &RequestOrigin, slots: usize, status: &str) {
        if let Some(log) = &self.log {
            log.native_activity(
                origin.turn,
                "native_batch",
                &serde_json::json!({
                    "turn_id": origin.turn,
                    "request_id": origin.request,
                    "slot_count": slots,
                    "status": status,
                }),
            );
        }
    }

    fn native_error(&mut self, reason: &str, outcomes: &mut Vec<Outcome>) -> PollEnd {
        self.log_turn_error = true;
        outcomes.push(Outcome::Notice(self.error_notice(reason)));
        PollEnd::Finished
    }
}

#[cfg(windows)]
fn is_windows_pseudo_name(name: &std::ffi::OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    name.encode_wide().next() == Some(b'=' as u16)
}

fn bounded_result(text: String, secrets: &SecretSet, limits: OutputLimits) -> String {
    let (text, _) = secrets.redact(&text);
    let text = exec::terminal::bounded_result(text, limits);
    let keys = secrets.snapshot();
    if !text.is_empty() && !keys.iter().any(|key| text.contains(key)) {
        return text;
    }
    const WITHHELD: &str = "[gev shell: result withheld]";
    if !keys.iter().any(|key| WITHHELD.contains(key)) {
        return WITHHELD.into();
    }
    // Keep the protocol content nonempty even for a credential equal to
    // a character in the fixed diagnostic.
    ('\u{2580}'..='\u{10ffff}')
        .find(|character| !keys.iter().any(|key| key.chars().eq([*character])))
        .expect("registered secrets cannot exhaust Unicode")
        .to_string()
}

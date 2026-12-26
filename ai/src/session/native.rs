use std::collections::HashSet;
use std::path::Path;

use super::*;
use crate::client::{
    build_native_request_body, CallArgumentError, CompletedResponse, NativeCall,
    ShellToolArguments, ToolResult, ToolResultError,
};

/// Bound the provider context independently of invocation counts and the input warning.
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const REMOVED_OUTPUT: &str = "output removed";
const SHORTENED_OUTPUT: &str = "[output shortened]";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TrimSummary {
    removed_results: usize,
    dropped_exchanges: usize,
    shortened_results: usize,
}

impl TrimSummary {
    pub(super) fn is_empty(&self) -> bool {
        self.removed_results == 0 && self.dropped_exchanges == 0 && self.shortened_results == 0
    }

    pub(super) fn notice(&self) -> String {
        let mut parts = Vec::new();
        if self.removed_results > 0 {
            parts.push(format!(
                "replaced {} oldest tool result{} with output removed",
                self.removed_results,
                if self.removed_results == 1 { "" } else { "s" }
            ));
        }
        if self.dropped_exchanges > 0 {
            parts.push(format!(
                "dropped {} oldest complete exchange{}",
                self.dropped_exchanges,
                if self.dropped_exchanges == 1 { "" } else { "s" }
            ));
        }
        if self.shortened_results > 0 {
            parts.push(format!(
                "shortened {} newest-batch result{}",
                self.shortened_results,
                if self.shortened_results == 1 { "" } else { "s" }
            ));
        }
        format!("context trimmed — {}", parts.join("; "))
    }
}

pub(super) struct Outbound {
    pub(super) typed: serde_json::Value,
    pub(super) body: Vec<u8>,
    pub(super) invalid_arguments: bool,
    pub(super) trim: TrimSummary,
    result_positions: Vec<(InvocationId, usize)>,
}

impl Outbound {
    pub(super) fn result_message_index(&self, invocation: InvocationId) -> Option<usize> {
        self.result_positions
            .iter()
            .rev()
            .find(|(id, _)| *id == invocation)
            .map(|(_, index)| *index)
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

fn serialize_request(
    cfg: &AiConfig,
    messages: &[Message],
    shell: &Option<(String, String)>,
) -> (serde_json::Value, Vec<u8>) {
    let typed = build_native_request_body(
        cfg,
        messages,
        shell
            .as_ref()
            .map(|(dialect, cwd)| (dialect.as_str(), cwd.as_str())),
    );
    let body = serde_json::to_vec(&typed).expect("request is representable as JSON");
    (typed, body)
}

fn request_fits(cfg: &AiConfig, messages: &[Message], shell: &Option<(String, String)>) -> bool {
    serialize_request(cfg, messages, shell).1.len() <= MAX_REQUEST_BYTES
}

fn tool_result_positions(messages: &[Message]) -> Vec<(InvocationId, usize)> {
    let mut positions = Vec::new();
    let mut wire_index = 0usize;
    for message in messages {
        match message {
            Message::ToolResults(results) => {
                for (index, result) in results.iter().enumerate() {
                    positions.push((result.invocation_id, wire_index + index));
                }
                wire_index += results.len();
            }
            _ => wire_index += 1,
        }
    }
    positions
}

fn batch_pair_at(messages: &[Message], index: usize) -> bool {
    matches!(messages.get(index), Some(Message::Assistant { calls, .. }) if !calls.is_empty())
        && matches!(messages.get(index + 1), Some(Message::ToolResults(_)))
}

fn newest_batch_pair(messages: &[Message]) -> Option<(usize, usize)> {
    (1..messages.len())
        .filter(|&index| batch_pair_at(messages, index))
        .last()
        .map(|index| (index, index + 1))
}

/// Ranges of complete history exchanges in oldest-first order, excluding the
/// newest tool batch (which is handled by shortening its results instead).
fn complete_exchange_ranges(
    messages: &[Message],
    newest_batch: Option<(usize, usize)>,
) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let last = messages.len().saturating_sub(1);
    let mut index = 1usize;
    while index < messages.len() {
        if batch_pair_at(messages, index) {
            if newest_batch != Some((index, index + 1)) {
                ranges.push((index, index + 2));
            }
            index += 2;
            continue;
        }
        match &messages[index] {
            Message::User(_) => {
                if matches!(
                    messages.get(index + 1),
                    Some(Message::Assistant { calls, .. }) if calls.is_empty()
                ) {
                    ranges.push((index, index + 2));
                    index += 2;
                    continue;
                }
                if batch_pair_at(messages, index + 1) {
                    if newest_batch != Some((index + 1, index + 2)) {
                        ranges.push((index, index + 3));
                        index += 3;
                        continue;
                    }
                } else if index != last && index + 1 < messages.len() {
                    ranges.push((index, index + 1));
                }
                index += 1;
            }
            Message::Assistant { calls, .. } if calls.is_empty() => {
                ranges.push((index, index + 1));
                index += 1;
            }
            _ => index += 1,
        }
    }
    ranges
}

fn removed_output_text(artifact: Option<&ArtifactReference>) -> String {
    match artifact {
        Some(artifact) if artifact.path.exists() => {
            format!("{REMOVED_OUTPUT} (saved file: {})", artifact.path.display())
        }
        _ => REMOVED_OUTPUT.to_string(),
    }
}

fn apply_output_replacements(
    messages: &mut [Message],
    eligible: &[(usize, usize)],
    originals: &[String],
    count: usize,
) {
    for (ordinal, &(message_index, result_index)) in eligible.iter().enumerate() {
        let Some(Message::ToolResults(results)) = messages.get_mut(message_index) else {
            continue;
        };
        let Some(result) = results.get_mut(result_index) else {
            continue;
        };
        result.bounded_text = if ordinal < count {
            removed_output_text(result.artifact.as_ref())
        } else {
            originals[ordinal].clone()
        };
    }
}

fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

fn shortened_text(original: &str, cap: usize) -> String {
    if original.len() <= cap {
        return original.to_string();
    }
    if cap >= SHORTENED_OUTPUT.len() {
        let prefix = truncate_utf8(original, cap - SHORTENED_OUTPUT.len());
        format!("{prefix}{SHORTENED_OUTPUT}")
    } else {
        truncate_utf8(original, cap).to_string()
    }
}

fn shorten_result(original: &ToolResult, cap: usize) -> ToolResult {
    let mut shortened = original.clone();
    shortened.bounded_text = shortened_text(&original.bounded_text, cap);
    shortened
}

fn trim_to_fit(
    cfg: &AiConfig,
    shell: &Option<(String, String)>,
    mut messages: Vec<Message>,
) -> Result<(Vec<Message>, TrimSummary), Refusal> {
    let mut summary = TrimSummary::default();
    if request_fits(cfg, &messages, shell) {
        return Ok((messages, summary));
    }

    // 1. Replace the oldest historical tool results (never the newest batch)
    // with a short removed-output notice that retains an existing saved path.
    let newest_results = newest_batch_pair(&messages).map(|(_, results)| results);
    let mut eligible = Vec::new();
    for (message_index, message) in messages.iter().enumerate() {
        if Some(message_index) == newest_results {
            continue;
        }
        if let Message::ToolResults(results) = message {
            eligible.extend((0..results.len()).map(|index| (message_index, index)));
        }
    }
    if !eligible.is_empty() {
        let originals: Vec<String> = eligible
            .iter()
            .map(|&(message_index, result_index)| {
                let Message::ToolResults(results) = &messages[message_index] else {
                    unreachable!()
                };
                results[result_index].bounded_text.clone()
            })
            .collect();
        apply_output_replacements(&mut messages, &eligible, &originals, eligible.len());
        if request_fits(cfg, &messages, shell) {
            let mut low = 0usize;
            let mut high = eligible.len();
            while low < high {
                let middle = low + (high - low) / 2;
                apply_output_replacements(&mut messages, &eligible, &originals, middle);
                if request_fits(cfg, &messages, shell) {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            apply_output_replacements(&mut messages, &eligible, &originals, low);
            summary.removed_results = low;
            return Ok((messages, summary));
        }
        summary.removed_results = eligible.len();
        // `messages` already has all eligible results replaced.
    }

    // 2. Drop the oldest complete exchanges until the request fits.
    while !request_fits(cfg, &messages, shell) {
        let newest_batch = newest_batch_pair(&messages);
        let ranges = complete_exchange_ranges(&messages, newest_batch);
        let Some(&(start, end)) = ranges.first() else {
            break;
        };
        messages.drain(start..end);
        summary.dropped_exchanges += 1;
    }
    if request_fits(cfg, &messages, shell) {
        return Ok((messages, summary));
    }

    // 3. If the newest tool batch alone is still too large, shorten its
    // results while keeping one result entry per call.
    let Some((_, results_index)) = newest_batch_pair(&messages) else {
        return Err(Refusal::ContextTooLarge);
    };
    let Message::ToolResults(original_results) = &messages[results_index] else {
        unreachable!()
    };
    let original_results = original_results.clone();
    if original_results.is_empty() {
        return Err(Refusal::ContextTooLarge);
    }
    let apply_cap = |messages: &mut [Message], cap: usize| {
        let results = original_results
            .iter()
            .map(|result| shorten_result(result, cap))
            .collect();
        messages[results_index] = Message::tool_results(results);
    };
    apply_cap(&mut messages, 0);
    if !request_fits(cfg, &messages, shell) {
        return Err(Refusal::ContextTooLarge);
    }
    let max_len = original_results
        .iter()
        .map(|result| result.bounded_text.len())
        .max()
        .unwrap_or(0);
    let mut low = 0usize;
    let mut high = max_len;
    while low < high {
        let middle = low + (high - low + 1) / 2;
        apply_cap(&mut messages, middle);
        if request_fits(cfg, &messages, shell) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    apply_cap(&mut messages, low);
    let Message::ToolResults(shortened_results) = &messages[results_index] else {
        unreachable!()
    };
    summary.shortened_results = original_results
        .iter()
        .zip(shortened_results.iter())
        .filter(|(original, shortened)| original.bounded_text != shortened.bounded_text)
        .count();
    if !request_fits(cfg, &messages, shell) {
        return Err(Refusal::ContextTooLarge);
    }
    Ok((messages, summary))
}

impl Session {
    pub(super) fn build_outbound<'a>(
        &'a self,
        cfg: &AiConfig,
        advertised: bool,
        tail: impl IntoIterator<Item = &'a Message>,
    ) -> Result<Outbound, Refusal> {
        let mut messages = vec![Message::system(self.turn_system(cfg))];
        messages.extend(self.history.iter().chain(tail).cloned());
        let shell = if advertised {
            let scope = self.exec_scope.as_ref();
            let dialect = scope
                .map(|scope| scope.shell.dialect.as_str())
                .unwrap_or(if cfg!(windows) { "powershell7" } else { "bash" });
            let cwd = scope
                .map(|scope| scope.base_cwd.clone())
                .unwrap_or_else(|| self.start_cwd.clone());
            Some((dialect.to_string(), cwd.to_string_lossy().into_owned()))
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
        let (messages, trim) = trim_to_fit(cfg, &shell, messages)?;
        let invalid_arguments = messages.iter().any(|message| {
            matches!(message, Message::Assistant { calls, .. }
                if calls.iter().any(|call| call.decoded_arguments.is_err()))
        });
        let (typed, body) = serialize_request(cfg, &messages, &shell);
        let result_positions = tool_result_positions(&messages);
        Ok(Outbound {
            typed,
            body,
            invalid_arguments,
            trim,
            result_positions,
        })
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
        let cwd = exec::resolve_lexical_path(&scope.base_cwd, raw_cwd);
        let timeout = args.timeout_s.unwrap_or(exec::DEFAULT_SHELL_TIMEOUT_S);
        let env = scope.child_environment(
            self.turn_config
                .as_ref()
                .map(|cfg| cfg.api_key_env.as_str()),
        );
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
        Ok((
            PreparedExecRequest {
                execution_id,
                dispatch_id: DispatchId::mint(),
                command: args.command,
                shell: scope.shell.clone(),
                cwd,
                env,
                timeout: Duration::from_secs(timeout),
                timeout_clamped: false,
                output_limits: limits,
                spill,
            },
            executor,
        ))
    }

    fn resolve_default_scope(&self) -> Result<ExecScope, String> {
        let cwd = self.start_cwd.clone();
        let source = match &self.execution_environment {
            Some(env) => env.clone(),
            None => std::env::vars_os().collect::<Vec<(OsString, OsString)>>(),
        };
        let source = exec::sanitize_environment(&source);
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
        let text = bounded_result(text, limits);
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
        let result_links: Vec<(InvocationId, String)> = batch
            .results
            .iter()
            .map(|result| (result.invocation_id, result.provider_call_id.clone()))
            .collect();
        let results = Message::tool_results(batch.results);
        let cfg = self.turn_config.as_ref().expect("committed turn");
        let key = match self.resolve_request_key(cfg) {
            KeyResolution::Key(value) => {
                self.secrets.add(Some(&value));
                Ok(Some(value))
            }
            KeyResolution::NoKey => Ok(None),
            outcome => Err(refusal_for(&outcome)),
        };
        // Commit the complete exchange before building the follow-up so
        // trimming only changes the outbound projection, never the
        // canonical history/session record.
        self.record_batch(&batch.origin, batch.slots.len(), "committed");
        self.history.extend([batch.assistant, results]);
        let cfg = self.turn_config.as_ref().expect("committed turn");
        let outbound = match self.build_outbound(cfg, true, []) {
            Ok(outbound) => outbound,
            Err(refusal) => {
                let reason = match refusal {
                    Refusal::ContextTooLarge => {
                        "request exceeds the conversation context bound after trimming".to_string()
                    }
                    other => mid_turn_refusal_text(other),
                };
                return self.native_error(&reason, outcomes);
            }
        };
        if !outbound.trim.is_empty() {
            outcomes.push(Outcome::Notice(outbound.trim.notice()));
        }
        let consumes: Vec<_> = result_links
            .into_iter()
            .map(|(invocation_id, provider_call_id)| ailog::ToolConsumption {
                origin_turn: batch.origin.turn,
                origin_request: batch.origin.request,
                invocation_id,
                provider_call_id,
                message_index: outbound
                    .result_message_index(invocation_id)
                    .expect("newest batch result remains in the outbound request"),
            })
            .collect();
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

fn bounded_result(text: String, limits: OutputLimits) -> String {
    let text = exec::terminal::bounded_result(text, limits);
    if text.is_empty() {
        "[gev shell: result unavailable]".into()
    } else {
        text
    }
}

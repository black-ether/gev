use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use super::file_tracking::Snapshot;
use super::*;
use crate::client::{
    build_request_with_tools, CallArgumentError, CompletedResponse, EditArguments, NativeArguments, NativeCall,
    NativeTools, ShellToolArguments, ToolResult, ToolResultError, EDIT_TOOL_NAME,
    SCHEDULE_TOOL_NAME, SHELL_TOOL_NAME,
};
use crate::edit::{AppliedEdit, BatchReport, RangeDetails, RangeOutcome};
use crate::schedule::{ScheduleError, ScheduleRequest, ScheduleResult};

#[derive(Clone, Copy, Default)]
pub(super) struct AdvertisedTools {
    pub(super) shell: bool,
    pub(super) schedule: bool,
    pub(super) edit: bool,
}

impl AdvertisedTools {
    pub(super) fn any(self) -> bool {
        self.shell || self.schedule || self.edit
    }
}

enum EditResultDetails<'a> {
    Range(&'a RangeDetails),
    Batch(&'a BatchReport),
    Create(&'a BatchReport),
}

struct EditWrite<'a> {
    supplied_path: &'a str,
    replacement_count: Option<usize>,
    range_details: Option<&'a RangeDetails>,
    file_index: Option<usize>,
    created: bool,
}

pub(super) struct ScheduleInFlight {
    slot: Option<usize>,
    result: Receiver<ScheduleResult>,
    cancelled: Arc<AtomicBool>,
}

impl ScheduleInFlight {
    fn abandon(&mut self) {
        self.slot = None;
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Drop for ScheduleInFlight {
    fn drop(&mut self) {
        self.abandon();
    }
}

/// Bound the provider context independently of invocation counts and the input warning.
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const REMOVED_OUTPUT: &str = "output removed";
const SHORTENED_OUTPUT: &str = "[output shortened]";
/// Emergency cap applied to the largest remaining unpinned tool results after
/// a provider length rejection; the ordinary ladder keeps its byte gate.
const RECOVERY_RESULT_CAP_BYTES: usize = 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TrimSummary {
    removed_results: usize,
    dropped_exchanges: usize,
    shortened_results: usize,
    trimmed_bytes: usize,
}

impl TrimSummary {
    pub(super) fn is_empty(&self) -> bool {
        self.removed_results == 0 && self.dropped_exchanges == 0 && self.shortened_results == 0
    }

    pub(super) fn trimmed_bytes(&self) -> usize {
        self.trimmed_bytes
    }

    pub(super) fn turn_stats(&self) -> (u64, u64) {
        let actions = self
            .removed_results
            .saturating_add(self.dropped_exchanges)
            .saturating_add(self.shortened_results);
        (
            u64::try_from(actions).unwrap_or(u64::MAX),
            u64::try_from(self.trimmed_bytes).unwrap_or(u64::MAX),
        )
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

    pub(super) fn merge(&mut self, other: &TrimSummary) {
        self.removed_results = self.removed_results.saturating_add(other.removed_results);
        self.dropped_exchanges = self.dropped_exchanges.saturating_add(other.dropped_exchanges);
        self.shortened_results = self.shortened_results.saturating_add(other.shortened_results);
        self.trimmed_bytes = self.trimmed_bytes.saturating_add(other.trimmed_bytes);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProjectionMode {
    Normal,
    Recovery,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CollapseReport {
    pub(super) segment_number: u64,
    pub(super) first_round: u64,
    pub(super) last_round: u64,
    pub(super) path: PathBuf,
    pub(super) removed_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FilelessWarning {
    pub(super) segment_number: u64,
    pub(super) first_round: u64,
    pub(super) last_round: u64,
}

struct Projection {
    messages: Vec<Message>,
    pinned: Vec<bool>,
}

pub(super) struct Outbound {
    pub(super) typed: serde_json::Value,
    pub(super) body: Vec<u8>,
    pub(super) invalid_arguments: bool,
    pub(super) trim: TrimSummary,
    pub(super) collapses: Vec<CollapseReport>,
    pub(super) fileless_warnings: Vec<FilelessWarning>,
    /// Pending tool-result call IDs whose full first presentation actually
    /// survived trimming in this dispatch.
    pub(super) presented_pending: Vec<String>,
    pub(super) trim_aliases: Vec<(String, String)>,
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

enum SlotState {
    Unprepared,
    Prepared {
        request: PreparedExecRequest,
        executor: Arc<dyn ShellExecutor>,
    },
    Admitted,
    Done,
}

enum BatchFileTracking {
    Pending,
    Active(Snapshot),
    Off,
}

pub(super) struct PendingBatch {
    origin: RequestOrigin,
    batch_id: u64,
    assistant: Message,
    segment_close: Option<segments::SegmentClose>,
    slots: Vec<Slot>,
    states: Vec<SlotState>,
    results: Vec<Option<ToolResult>>,
    queue: VecDeque<usize>,
    schedule_queue: VecDeque<(usize, ScheduleRequest)>,
    /// First slot still to prepare or the edit at the end of the prepared segment.
    next_slot: usize,
    edit_committed: bool,
    file_tracking: BatchFileTracking,
    shell_segment_ordinal: u64,
}

impl PendingBatch {
    fn calls(&self) -> &[NativeCall] {
        let Message::Assistant { calls, .. } = &self.assistant else {
            unreachable!("a native batch always starts with its assistant message");
        };
        calls
    }

}

fn serialize_request(
    cfg: &AiConfig,
    messages: &[Message],
    tools: NativeTools<'_>,
) -> (serde_json::Value, Vec<u8>) {
    let typed = build_request_with_tools(cfg, messages, tools);
    let body = serde_json::to_vec(&typed).expect("request is representable as JSON");
    (typed, body)
}

fn request_fits(cfg: &AiConfig, messages: &[Message], tools: NativeTools<'_>) -> bool {
    serialize_request(cfg, messages, tools).1.len() <= MAX_REQUEST_BYTES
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

fn edit_result_in_pair(messages: &[Message], results_index: usize, result: &ToolResult) -> bool {
    matches!(
        results_index.checked_sub(1).and_then(|index| messages.get(index)),
        Some(Message::Assistant { calls, .. })
            if calls.iter().any(|call| call.name == EDIT_TOOL_NAME
                && call.provider_call_id == result.provider_call_id)
    )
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

/// Ranges of unpinned, non-user complete history units in oldest-first order,
/// excluding the newest tool batch (which is handled by shortening its results
/// instead). A unit is either an assistant message without calls or an
/// assistant-with-calls message paired with its following ToolResults. User
/// messages and pinned tool results are never part of a droppable unit.
fn complete_exchange_ranges(
    messages: &[Message],
    pinned: &[bool],
    newest_batch: Option<(usize, usize)>,
) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut index = 1usize;
    while index < messages.len() {
        if batch_pair_at(messages, index) {
            let pinned_here = pinned.get(index).copied().unwrap_or(false)
                || pinned.get(index + 1).copied().unwrap_or(false);
            if newest_batch != Some((index, index + 1)) && !pinned_here {
                ranges.push((index, index + 2));
            }
            index += 2;
            continue;
        }
        match &messages[index] {
            Message::Assistant { calls, .. } if calls.is_empty() => {
                if !pinned.get(index).copied().unwrap_or(false) {
                    ranges.push((index, index + 1));
                }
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
    projection: &mut Projection,
    eligible: &[(usize, usize)],
    originals: &[String],
    count: usize,
) -> usize {
    let mut dropped_bytes = 0usize;
    for (ordinal, &(message_index, result_index)) in eligible.iter().enumerate() {
        let Some(Message::ToolResults(results)) = projection.messages.get_mut(message_index) else {
            continue;
        };
        let Some(result) = results.get_mut(result_index) else {
            continue;
        };
        let replacement = if ordinal < count {
            removed_output_text(result.artifact.as_ref())
        } else {
            originals[ordinal].clone()
        };
        if result.bounded_text != replacement {
            dropped_bytes = dropped_bytes
                .saturating_add(result.bounded_text.len().saturating_sub(replacement.len()));
            result.bounded_text = replacement;
        }
    }
    dropped_bytes
}

fn message_content_bytes(message: &Message) -> usize {
    match message {
        Message::System(text) | Message::User(text) => text.len(),
        Message::Assistant { text, calls, .. } => text
            .as_deref()
            .unwrap_or_default()
            .len()
            .saturating_add(
                calls
                    .iter()
                    .map(|call| call.arguments_json.len())
                    .sum::<usize>(),
            ),
        Message::ToolResults(results) => results
            .iter()
            .map(|result| result.bounded_text.len())
            .sum(),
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
    tools: NativeTools<'_>,
    mut projection: Projection,
) -> Result<(Projection, TrimSummary), Refusal> {
    let mut summary = TrimSummary::default();
    if request_fits(cfg, &projection.messages, tools) {
        return Ok((projection, summary));
    }

    // 1. Replace the oldest unpinned historical tool results (never the newest
    // batch and never pinned results) with a short removed-output notice that
    // retains an existing saved path.
    let newest_results = newest_batch_pair(&projection.messages).map(|(_, results)| results);
    let mut eligible = Vec::new();
    for (message_index, message) in projection.messages.iter().enumerate() {
        if Some(message_index) == newest_results
            || projection.pinned.get(message_index).copied().unwrap_or(false)
        {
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
                let Message::ToolResults(results) = &projection.messages[message_index] else {
                    unreachable!()
                };
                results[result_index].bounded_text.clone()
            })
            .collect();
        let all_removed_bytes =
            apply_output_replacements(&mut projection, &eligible, &originals, eligible.len());
        if request_fits(cfg, &projection.messages, tools) {
            let mut low = 0usize;
            let mut high = eligible.len();
            while low < high {
                let middle = low + (high - low) / 2;
                apply_output_replacements(&mut projection, &eligible, &originals, middle);
                if request_fits(cfg, &projection.messages, tools) {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            let removed_bytes =
                apply_output_replacements(&mut projection, &eligible, &originals, low);
            summary.removed_results = low;
            summary.trimmed_bytes = summary.trimmed_bytes.saturating_add(removed_bytes);
            return Ok((projection, summary));
        }
        summary.removed_results = eligible.len();
        summary.trimmed_bytes = summary.trimmed_bytes.saturating_add(all_removed_bytes);
        // `projection` already has all eligible results replaced.
    }

    // 2. Drop the oldest unpinned, non-user complete exchanges until the
    // request fits.
    while !request_fits(cfg, &projection.messages, tools) {
        let newest_batch = newest_batch_pair(&projection.messages);
        let ranges =
            complete_exchange_ranges(&projection.messages, &projection.pinned, newest_batch);
        let Some(&(start, end)) = ranges.first() else {
            break;
        };
        let dropped_bytes: usize = projection.messages[start..end]
            .iter()
            .map(message_content_bytes)
            .sum();
        projection.messages.drain(start..end);
        projection.pinned.drain(start..end);
        summary.dropped_exchanges += 1;
        summary.trimmed_bytes = summary.trimmed_bytes.saturating_add(dropped_bytes);
    }
    if request_fits(cfg, &projection.messages, tools) {
        return Ok((projection, summary));
    }

    // 3. If the newest tool batch alone is still too large, shorten its
    // unpinned results while keeping one result entry per call.
    let Some((_, results_index)) = newest_batch_pair(&projection.messages) else {
        return Err(Refusal::ContextTooLarge);
    };
    if projection
        .pinned
        .get(results_index)
        .copied()
        .unwrap_or(false)
    {
        return Err(Refusal::ContextTooLarge);
    }
    let Message::ToolResults(original_results) = &projection.messages[results_index] else {
        unreachable!()
    };
    let original_results = original_results.clone();
    if original_results.is_empty() {
        return Err(Refusal::ContextTooLarge);
    }
    let apply_cap = |projection: &mut Projection, cap: usize| {
        let results = original_results
            .iter()
            .map(|result| {
                if edit_result_in_pair(&projection.messages, results_index, result) {
                    result.clone()
                } else {
                    shorten_result(result, cap)
                }
            })
            .collect();
        projection.messages[results_index] = Message::tool_results(results);
    };
    apply_cap(&mut projection, 0);
    if !request_fits(cfg, &projection.messages, tools) {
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
        apply_cap(&mut projection, middle);
        if request_fits(cfg, &projection.messages, tools) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    apply_cap(&mut projection, low);
    let Message::ToolResults(shortened_results) = &projection.messages[results_index] else {
        unreachable!()
    };
    let mut changed_results = 0usize;
    let mut dropped_bytes = 0usize;
    for (original, shortened) in original_results.iter().zip(shortened_results.iter()) {
        if original.bounded_text != shortened.bounded_text {
            changed_results += 1;
            dropped_bytes = dropped_bytes.saturating_add(
                original
                    .bounded_text
                    .len()
                    .saturating_sub(shortened.bounded_text.len()),
            );
        }
    }
    summary.shortened_results = changed_results;
    summary.trimmed_bytes = summary.trimmed_bytes.saturating_add(dropped_bytes);
    if !request_fits(cfg, &projection.messages, tools) {
        return Err(Refusal::ContextTooLarge);
    }
    Ok((projection, summary))
}

/// Forced reactive pass for a provider length rejection: stub every unpinned
/// historical (non-newest-batch) tool result oldest-first, then cap every
/// remaining unpinned result, including the newest batch's. Pinned results are
/// exempt. Runs regardless of the ordinary 8 MiB gate.
fn forced_recovery_shorten(mut projection: Projection) -> (Projection, TrimSummary) {
    let mut summary = TrimSummary::default();
    let newest_results = newest_batch_pair(&projection.messages).map(|(_, results)| results);
    let mut eligible = Vec::new();
    for (message_index, message) in projection.messages.iter().enumerate() {
        if Some(message_index) == newest_results
            || projection.pinned.get(message_index).copied().unwrap_or(false)
        {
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
                let Message::ToolResults(results) = &projection.messages[message_index] else {
                    unreachable!()
                };
                results[result_index].bounded_text.clone()
            })
            .collect();
        let dropped_bytes =
            apply_output_replacements(&mut projection, &eligible, &originals, eligible.len());
        let mut changed = 0usize;
        for (ordinal, &(message_index, result_index)) in eligible.iter().enumerate() {
            if let Some(Message::ToolResults(results)) = projection.messages.get(message_index) {
                if let Some(result) = results.get(result_index) {
                    if result.bounded_text != originals[ordinal] {
                        changed += 1;
                    }
                }
            }
        }
        summary.removed_results = changed;
        summary.trimmed_bytes = summary.trimmed_bytes.saturating_add(dropped_bytes);
    }

    let immediate_edit_results: HashSet<_> = newest_results
        .and_then(|index| match &projection.messages[index] {
            Message::ToolResults(results) => Some(
                results
                    .iter()
                    .filter(|result| edit_result_in_pair(&projection.messages, index, result))
                    .map(|result| result.provider_call_id.clone())
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default();
    let mut shortened = 0usize;
    let mut dropped_bytes = 0usize;
    {
        let Projection { messages, pinned } = &mut projection;
        for (message_index, message) in messages.iter_mut().enumerate() {
            if pinned.get(message_index).copied().unwrap_or(false) {
                continue;
            }
            if let Message::ToolResults(results) = message {
                for result in results.iter_mut() {
                    if Some(message_index) == newest_results
                        && immediate_edit_results.contains(&result.provider_call_id)
                    {
                        continue;
                    }
                    if result.bounded_text.len() > RECOVERY_RESULT_CAP_BYTES {
                        let before = result.bounded_text.len();
                        result.bounded_text =
                            shortened_text(&result.bounded_text, RECOVERY_RESULT_CAP_BYTES);
                        let after = result.bounded_text.len();
                        if after < before {
                            shortened += 1;
                            dropped_bytes = dropped_bytes.saturating_add(before - after);
                        }
                    }
                }
            }
        }
    }
    summary.shortened_results = shortened;
    summary.trimmed_bytes = summary.trimmed_bytes.saturating_add(dropped_bytes);
    (projection, summary)
}

impl Session {
    fn tool_result_is_trim_bypassed(
        &self,
        results_index: usize,
        call_id: &str,
        policy: &segments::SegmentPolicy,
    ) -> bool {
        let Some(Message::Assistant { calls, .. }) = results_index
            .checked_sub(1)
            .and_then(|index| self.history.get(index))
        else {
            return false;
        };
        let Some(call) = calls
            .iter()
            .find(|call| call.provider_call_id == call_id)
        else {
            return false;
        };
        if call.name == EDIT_TOOL_NAME {
            return true;
        }
        if policy.tool_result_trim_bypass_extensions.is_empty()
            && policy.tool_result_trim_bypass_paths.is_empty()
        {
            return false;
        }
        let Some(command) = tool_trims::command_from_arguments_json(&call.arguments_json) else {
            return false;
        };
        tool_trims::command_bypasses(
            &command,
            &policy.tool_result_trim_bypass_extensions,
            &policy.tool_result_trim_bypass_paths,
        )
    }

    pub(super) fn known_call_ids(&self) -> HashSet<String> {
        let mut ids = HashSet::new();
        for message in &self.history {
            match message {
                Message::Assistant { calls, .. } => {
                    for call in calls {
                        ids.insert(call.provider_call_id.clone());
                    }
                }
                Message::ToolResults(results) => {
                    for result in results {
                        ids.insert(result.provider_call_id.clone());
                    }
                }
                _ => {}
            }
        }
        if let Some(batch) = &self.pending_batch {
            for call in batch.calls() {
                ids.insert(call.provider_call_id.clone());
            }
        }
        ids
    }

    fn trim_candidates(
        &self,
        policy: &segments::SegmentPolicy,
    ) -> (HashMap<String, String>, Vec<tool_trims::NotedResult>) {
        let mut expected = HashMap::new();
        let mut noted_order = Vec::new();
        if !policy.trim_enabled() {
            return (expected, noted_order);
        }
        let first_end = self.segments.first_segment_end(self.history.len());
        for (index, message) in self.history.iter().enumerate() {
            if index < first_end {
                continue;
            }
            if let Message::ToolResults(results) = message {
                for result in results {
                    let call_id = &result.provider_call_id;
                    if result.bounded_text.len() >= policy.tool_result_trim_threshold_bytes
                        && self.tool_trims.is_unresolved(call_id)
                        && !expected.contains_key(call_id)
                        && !self.tool_result_is_trim_bypassed(index, call_id, policy)
                    {
                        expected.insert(
                            call_id.clone(),
                            tool_trims::first_presentation(call_id, &result.bounded_text),
                        );
                        noted_order.push(tool_trims::NotedResult {
                            call_id: call_id.clone(),
                            alias: String::new(),
                            bytes: result.bounded_text.len(),
                            lines: tool_trims::output_lines(&result.bounded_text).len(),
                        });
                    }
                }
            }
        }
        let reserved = self.known_call_ids();
        tool_trims::assign_aliases(&mut noted_order, &reserved);
        (expected, noted_order)
    }

    fn project_messages(
        &self,
        system: &str,
        tail: &[Message],
        armed: bool,
        collapsed: &HashSet<u64>,
        management_enabled: bool,
        trim_policy: &segments::SegmentPolicy,
        noted: &HashSet<String>,
        noted_order: &[tool_trims::NotedResult],
    ) -> Projection {
        let history = &self.history;
        let trim_enabled = trim_policy.trim_enabled();
        let closed = self.segments.closed_segments();
        let first_end = self.segments.first_segment_end(history.len());
        let mut messages = vec![Message::system(system)];
        let mut pinned = vec![true];
        let mut index = 0usize;
        while index < history.len() {
            if let Some(segment) = closed
                .iter()
                .find(|segment| segment.history_start == index && segment.history_end <= history.len())
            {
                if management_enabled && collapsed.contains(&segment.segment_number) {
                    if let Some(entry) = segment.index_entry.as_ref() {
                        messages.push(Message::user(entry.clone()));
                        pinned.push(true);
                        for inner in segment.history_start..segment.history_end {
                            match &history[inner] {
                                Message::User(_) => {
                                    messages.push(history[inner].clone());
                                    pinned.push(true);
                                }
                                Message::ToolResults(_) if segment.segment_number == 1 => {
                                    messages.push(history[inner].clone());
                                    pinned.push(true);
                                }
                                _ => {}
                            }
                        }
                        index = segment.history_end;
                        continue;
                    }
                }
            }
            let mut projected = history[index].clone();
            if trim_enabled {
                if let Message::Assistant {
                    text: Some(text), ..
                } = &mut projected
                {
                    let spans = self.tool_trims.consumed_spans(index);
                    if !spans.is_empty() {
                        *text = tool_trims::strip_consumed(text, spans);
                    }
                }
            }
            if management_enabled && self.segments.is_strip_boundary(index) {
                if let Message::Assistant {
                    text: Some(text), ..
                } = &mut projected
                {
                    *text = segments::strip_checkpoint_block(text);
                }
            }
            if trim_enabled && !(index < first_end) {
                if let Message::ToolResults(results) = &mut projected {
                    for result in results.iter_mut() {
                        if self.tool_result_is_trim_bypassed(
                            index,
                            &result.provider_call_id,
                            trim_policy,
                        ) {
                            continue;
                        }
                        match self.tool_trims.state(&result.provider_call_id) {
                            Some(tool_trims::State::Trimmed {
                                summary,
                                keep,
                                saved,
                            }) => {
                                let original = result.bounded_text.clone();
                                result.bounded_text = tool_trims::replacement(
                                    &result.provider_call_id,
                                    &original,
                                    summary,
                                    keep,
                                    saved,
                                );
                            }
                            Some(tool_trims::State::KeptAll)
                            | Some(tool_trims::State::Declined) => {}
                            Some(tool_trims::State::Pending) | None => {
                                if noted.contains(&result.provider_call_id) {
                                    let original = result.bounded_text.clone();
                                    result.bounded_text = tool_trims::first_presentation(
                                        &result.provider_call_id,
                                        &original,
                                    );
                                }
                            }
                        }
                    }
                }
            }
            let pin = matches!(projected, Message::User(_))
                || (matches!(projected, Message::ToolResults(_)) && index < first_end);
            messages.push(projected);
            pinned.push(pin);
            index += 1;
        }
        for message in tail {
            let pin = matches!(message, Message::User(_));
            messages.push(message.clone());
            pinned.push(pin);
        }
        if trim_enabled && !noted_order.is_empty() {
            messages.push(Message::user(tool_trims::solicitation_note(noted_order)));
            pinned.push(true);
        }
        if let Some(note) = repeated_refusal_note(history) {
            messages.push(Message::user(note));
            pinned.push(true);
        }
        if armed {
            messages.push(Message::user(segments::SOLICITATION_NOTE));
            pinned.push(true);
        }
        Projection { messages, pinned }
    }

    pub(super) fn build_outbound<'a>(
        &mut self,
        cfg: &AiConfig,
        advertised: AdvertisedTools,
        tail: impl IntoIterator<Item = &'a Message>,
        mode: ProjectionMode,
    ) -> Result<Outbound, Refusal> {
        let tail: Vec<Message> = tail.into_iter().cloned().collect();
        let policy = segments::SegmentPolicy::from_config(cfg);
        let management_enabled = policy.enabled();
        let trim_enabled = policy.trim_enabled();
        self.segments.set_policy(policy.clone());
        let armed = management_enabled && self.segments.next_request_armed();
        let (expected_trims, noted_order) = if trim_enabled {
            self.trim_candidates(&policy)
        } else {
            (HashMap::new(), Vec::new())
        };
        let noted_trims: HashSet<String> = noted_order
            .iter()
            .map(|entry| entry.call_id.clone())
            .collect();
        let system = self.turn_system(cfg);
        let shell = if advertised.shell {
            let scope = self.exec_scope.as_ref();
            let dialect = scope
                .map(|scope| scope.shell.dialect.as_str())
                .unwrap_or("unavailable");
            let cwd = scope
                .map(|scope| scope.base_cwd.clone())
                .unwrap_or_else(|| self.start_cwd.clone());
            Some((dialect.to_string(), cwd.to_string_lossy().into_owned()))
        } else {
            None
        };
        let tools = NativeTools {
            shell: shell
                .as_ref()
                .map(|(dialect, cwd)| (dialect.as_str(), cwd.as_str())),
            schedule: advertised.schedule,
            edit: advertised.edit,
        };
        let window = cfg.context_window;
        let mut collapsed: HashSet<u64> = if management_enabled {
            self.segments.collapsed_segments().clone()
        } else {
            HashSet::new()
        };
        let mut current = self.project_messages(
            &system,
            &tail,
            armed,
            &collapsed,
            management_enabled,
            &policy,
            &noted_trims,
            &noted_order,
        );
        let mut current_len = serialize_request(cfg, &current.messages, tools).1.len();
        let mut new_collapsed: Vec<u64> = Vec::new();
        let mut collapse_reports: Vec<CollapseReport> = Vec::new();
        let mut warnings: Vec<FilelessWarning> = Vec::new();
        let mut warned_local: HashSet<u64> = HashSet::new();

        if management_enabled {
            if mode == ProjectionMode::Recovery {
                let closed = self.segments.closed_segments().to_vec();
                for segment in closed {
                    if collapsed.contains(&segment.segment_number) {
                        continue;
                    }
                    if let (Some(path), Some(_)) =
                        (segment.file.as_ref(), segment.index_entry.as_ref())
                    {
                        let mut next_set = collapsed.clone();
                        next_set.insert(segment.segment_number);
                        let next = self.project_messages(
                            &system,
                            &tail,
                            armed,
                            &next_set,
                            management_enabled,
                            &policy,
                            &noted_trims,
                            &noted_order,
                        );
                        let next_len = serialize_request(cfg, &next.messages, tools).1.len();
                        collapse_reports.push(CollapseReport {
                            segment_number: segment.segment_number,
                            first_round: segment.first_round,
                            last_round: segment.last_round,
                            path: path.clone(),
                            removed_bytes: current_len.saturating_sub(next_len),
                        });
                        new_collapsed.push(segment.segment_number);
                        collapsed = next_set;
                        current = next;
                        current_len = next_len;
                    } else if !self.segments.fileless_warned(segment.segment_number)
                        && warned_local.insert(segment.segment_number)
                    {
                        warnings.push(FilelessWarning {
                            segment_number: segment.segment_number,
                            first_round: segment.first_round,
                            last_round: segment.last_round,
                        });
                    }
                }
            } else if self.segments.collapse_triggered(window) {
                let closed = self.segments.closed_segments().to_vec();
                let protect = usize::try_from(policy.collapse_protect_recent_segments)
                    .unwrap_or(usize::MAX);
                let eligible_len = closed.len().saturating_sub(protect);
                let eligible = &closed[..eligible_len];
                let mut removed_from_anchor = 0usize;
                if !self.segments.collapse_target_met(window, 0) {
                    for segment in eligible {
                        if collapsed.contains(&segment.segment_number) {
                            continue;
                        }
                        if let (Some(path), Some(_)) =
                            (segment.file.as_ref(), segment.index_entry.as_ref())
                        {
                            let mut next_set = collapsed.clone();
                            next_set.insert(segment.segment_number);
                            let next = self.project_messages(
                                &system,
                                &tail,
                                armed,
                                &next_set,
                                management_enabled,
                                &policy,
                                &noted_trims,
                                &noted_order,
                            );
                            let next_len = serialize_request(cfg, &next.messages, tools).1.len();
                            let removed = current_len.saturating_sub(next_len);
                            collapse_reports.push(CollapseReport {
                                segment_number: segment.segment_number,
                                first_round: segment.first_round,
                                last_round: segment.last_round,
                                path: path.clone(),
                                removed_bytes: removed,
                            });
                            new_collapsed.push(segment.segment_number);
                            removed_from_anchor = removed_from_anchor.saturating_add(removed);
                            collapsed = next_set;
                            current = next;
                            current_len = next_len;
                            if self.segments.collapse_target_met(window, removed_from_anchor) {
                                break;
                            }
                        } else if !self.segments.fileless_warned(segment.segment_number)
                            && warned_local.insert(segment.segment_number)
                        {
                            warnings.push(FilelessWarning {
                                segment_number: segment.segment_number,
                                first_round: segment.first_round,
                                last_round: segment.last_round,
                            });
                        }
                    }
                }
            }
        }

        let (projection, trim) = if mode == ProjectionMode::Recovery && management_enabled {
            let (projected, mut forced_summary) = forced_recovery_shorten(current);
            let (projected, extra) = trim_to_fit(cfg, tools, projected)?;
            forced_summary.merge(&extra);
            (projected, forced_summary)
        } else {
            trim_to_fit(cfg, tools, current)?
        };
        if !advertised.any()
            && projection.messages.iter().any(|message| match message {
                Message::Assistant { calls, .. } => !calls.is_empty(),
                Message::ToolResults(_) => true,
                _ => false,
            })
        {
            return Err(Refusal::ReplayRequiresReset);
        }
        let invalid_arguments = projection.messages.iter().any(|message| {
            matches!(message, Message::Assistant { calls, .. }
                if calls.iter().any(|call| call.decoded_arguments.is_err()))
        });
        let mut presented_pending = Vec::new();
        if trim_enabled {
            for message in &projection.messages {
                if let Message::ToolResults(results) = message {
                    for result in results {
                        if let Some(expected) = expected_trims.get(&result.provider_call_id) {
                            if &result.bounded_text == expected
                                && !presented_pending.contains(&result.provider_call_id)
                            {
                                presented_pending.push(result.provider_call_id.clone());
                            }
                        }
                    }
                }
            }
        }
        let (typed, body) = serialize_request(cfg, &projection.messages, tools);
        let result_positions = tool_result_positions(&projection.messages);
        let newly_warned: Vec<u64> = warnings
            .iter()
            .map(|warning| warning.segment_number)
            .collect();
        self.segments
            .apply_projection(&new_collapsed, &newly_warned);
        if trim_enabled {
            for call_id in expected_trims.keys() {
                self.tool_trims.mark_pending(call_id);
            }
        }
        let trim_aliases = tool_trims::aliases_from_noted(&noted_order);
        Ok(Outbound {
            typed,
            body,
            invalid_arguments,
            trim,
            collapses: collapse_reports,
            fileless_warnings: warnings,
            presented_pending,
            trim_aliases,
            result_positions,
        })
    }

    pub(super) fn accept_native_response(
        &mut self,
        response: CompletedResponse,
        outcomes: &mut Vec<Outcome>,
    ) -> PollEnd {
        if !self.advertised_tools.any() {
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
            if let Some(tool) = textual_tool_call(&response.text).filter(|tool| match *tool {
                SHELL_TOOL_NAME => self.advertised_tools.shell,
                EDIT_TOOL_NAME => self.advertised_tools.edit,
                _ => false,
            }) {
                let execute = tool == SHELL_TOOL_NAME
                    && !self.embedded_cli_edits
                    && self
                        .turn_config
                        .as_ref()
                        .is_some_and(|cfg| cfg.textual_tool_calls_execute);
                if execute && self.textual_tool_executions < 10 {
                    let mut response = response;
                    self.textual_tool_executions += 1;
                    let arguments = textual_shell_arguments(&response.text)
                        .expect("detector validated the shape");
                    response.calls = vec![NativeCall {
                        ordinal: 0,
                        provider_index: 0,
                        provider_call_id: format!(
                            "textual-{}",
                            self.textual_tool_executions
                        ),
                        name: "shell".to_string(),
                        decoded_arguments: crate::client::decode_native_call_arguments(
                            "shell",
                            &arguments,
                        ),
                        arguments_json: arguments,
                        extras: serde_json::Map::new(),
                        function_extras: serde_json::Map::new(),
                    }];
                    response.finish_reason = Some("tool_calls".to_string());
                    response.text = String::new();
                    outcomes.push(Outcome::Notice(
                        "executing a shell call the model printed as text (textual_tool_calls = \"execute\")"
                            .into(),
                    ));
                    return self.accept_native_response(response, outcomes);
                }
                if self.textual_tool_nudges < 2 {
                    return self.nudge_textual_tool_call(response, tool, outcomes);
                }
            }
            return self.finish_done(
                response.usage,
                response.reasoning_replay,
                Some(response.text),
                outcomes,
            );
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
        let response_text = response.text.clone();
        let prompt_tokens = Self::prompt_tokens(response.usage.as_ref());
        let policy = self.segment_policy();
        self.segments.set_policy(policy);
        self.segments
            .observe_usage(prompt_tokens, self.request_projected_bytes);
        let segment_close = self.segments.on_response(
            &response_text,
            prompt_tokens,
            self.context_window(),
        );
        self.cur_answer.clear();
        self.cur_reasoning.clear();
        self.cancel = None;
        let origin = self.request_origin();
        let slots: Vec<Slot> = response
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
        let slot_count = slots.len();
        self.native_batch_seq = self.native_batch_seq.saturating_add(1);
        let batch_id = self.native_batch_seq;
        self.pending_batch = Some(PendingBatch {
            origin,
            batch_id,
            assistant: Message::assistant(
                Some(response.text),
                response.reasoning_replay,
                response.calls,
            ),
            segment_close,
            slots,
            states: (0..slot_count).map(|_| SlotState::Unprepared).collect(),
            results: (0..slot_count).map(|_| None).collect(),
            queue: VecDeque::new(),
            schedule_queue: VecDeque::new(),
            next_slot: 0,
            edit_committed: false,
            file_tracking: BatchFileTracking::Pending,
            shell_segment_ordinal: 0,
        });
        outcomes.push(Outcome::AnswerCompleted {
            usage: response.usage,
            disposition: AnswerDisposition::ToolBatch,
        });
        self.advance_native_batch(outcomes)
    }

    /// Replay the assistant prose as text and ask for a native call.
    /// Capped at two nudges per turn by the caller.
    fn nudge_textual_tool_call(
        &mut self,
        response: CompletedResponse,
        tool: &str,
        outcomes: &mut Vec<Outcome>,
    ) -> PollEnd {
        self.textual_tool_nudges += 1;
        self.cur_answer.clear();
        self.cur_reasoning.clear();
        self.cancel = None;
        self.history.push(Message::assistant(
            Some(response.text),
            response.reasoning_replay,
            Vec::new(),
        ));
        outcomes.push(Outcome::AnswerCompleted {
            usage: response.usage,
            disposition: AnswerDisposition::ToolBatch,
        });
        outcomes.push(Outcome::Notice(format!(
            "the model printed a tool call as text; asking it to use the {tool} tool"
        )));
        self.absorb_context_detection();
        let cfg = self.turn_config.clone().expect("committed turn");
        let key = match self.resolve_request_key(&cfg) {
            KeyResolution::Key(value) => {
                self.secrets.add(Some(&value));
                Some(value)
            }
            KeyResolution::NoKey => None,
            outcome => return self.native_error(&mid_turn_refusal_text(refusal_for(&outcome)), outcomes),
        };
        let note = Message::user(format!(
            "[system note] That JSON was printed as text, so nothing ran. Emit the same call through the {tool} tool instead of printing it, then continue your task."
        ));
        let outbound = match self.build_outbound(&cfg, self.advertised_tools, [&note], ProjectionMode::Normal) {
            Ok(outbound) => outbound,
            Err(_) => {
                return self.native_error(
                    "request exceeds the conversation context bound after trimming",
                    outcomes,
                )
            }
        };
        self.record_projection(&outbound, outcomes);
        self.dispatch_with(key, outbound, &[], false);
        PollEnd::Redispatched
    }

    pub(super) fn advance_native_batch(&mut self, outcomes: &mut Vec<Outcome>) -> PollEnd {
        if self.pending_batch.is_none() {
            return PollEnd::Finished;
        }
        self.prepare_native_segment(outcomes);
        self.advance_schedule(outcomes);
        loop {
            if self.exec_live.len() >= self.parallel_limit() {
                break;
            }
            let Some(index) = self
                .pending_batch
                .as_ref()
                .and_then(|batch| batch.queue.front().copied())
            else {
                break;
            };
            let batch_origin = self.pending_batch.as_ref().unwrap().origin.clone();
            if self.earlier_batch_custody_outstanding(&batch_origin) {
                self.pending_batch.as_mut().unwrap().queue.pop_front();
                self.refuse_slot(
                    index,
                    ToolResultError::Custody,
                    "another execution or its cleanup is still active".to_string(),
                    outcomes,
                );
                continue;
            }
            let admission = {
                let batch = self.pending_batch.as_ref().unwrap();
                match &batch.states[index] {
                    SlotState::Prepared { executor, .. } => {
                        executor.admission_status_with_pending(self.exec_live.len())
                    }
                    _ => crate::exec::AdmissionStatus::Ready,
                }
            };
            match admission {
                crate::exec::AdmissionStatus::Ready => {
                    let (request, executor) = {
                        let batch = self.pending_batch.as_mut().unwrap();
                        batch.queue.pop_front();
                        match std::mem::replace(&mut batch.states[index], SlotState::Admitted) {
                            SlotState::Prepared { request, executor } => (request, executor),
                            _ => continue,
                        }
                    };
                    let invocation = self.pending_batch.as_ref().unwrap().slots[index].invocation;
                    let first_in_shell_segment = matches!(
                        self.pending_batch.as_ref().unwrap().file_tracking,
                        BatchFileTracking::Pending
                    );
                    let snapshot = first_in_shell_segment
                        .then(|| Snapshot::capture(&self.worktree_dir()))
                        .flatten();
                    let display_command = request.command.clone();
                    match self.start_execution(request, executor, Some(invocation)) {
                        Ok(description) => {
                            if first_in_shell_segment {
                                let batch = self.pending_batch.as_mut().unwrap();
                                batch.shell_segment_ordinal += 1;
                                batch.file_tracking = snapshot.map_or(
                                    BatchFileTracking::Off, BatchFileTracking::Active,
                                );
                            }
                            self.segments
                                .record_command(description.command.text.clone());
                            outcomes.push(Outcome::ExecutionStarted {
                                execution_id: description.execution_id,
                                command: display_command,
                            })
                        }
                        Err(reason) => {
                            self.refuse_slot(
                                index,
                                ToolResultError::Admission,
                                reason.to_string(),
                                outcomes,
                            );
                        }
                    }
                }
                crate::exec::AdmissionStatus::CapacityFull => {
                    if !self.exec_live.is_empty() {
                        break;
                    }
                    self.pending_batch.as_mut().unwrap().queue.pop_front();
                    self.refuse_slot(
                        index,
                        ToolResultError::Custody,
                        "custody registry capacity exhausted; execution refused before spawn"
                            .to_string(),
                        outcomes,
                    );
                }
                crate::exec::AdmissionStatus::Refused(reason) => {
                    self.pending_batch.as_mut().unwrap().queue.pop_front();
                    self.refuse_slot(index, ToolResultError::Custody, reason, outcomes);
                }
            }
        }
        let batch = self.pending_batch.as_ref().unwrap();
        let drained = batch.queue.is_empty()
            && self.exec_live.is_empty()
            && batch.schedule_queue.is_empty()
            && self
                .schedule_in_flight
                .as_ref()
                .is_none_or(|submission| {
                    submission.slot.is_none() && batch.next_slot == batch.slots.len()
                });
        if drained {
            if batch.next_slot < batch.slots.len() {
                // One edit per poll lets the host observe cancellation between
                // writes and before admitting the next segment.
                self.settle_edit_barrier(outcomes);
                return PollEnd::Running;
            }
            let missing: Vec<usize> = {
                let batch = self.pending_batch.as_ref().unwrap();
                batch
                    .results
                    .iter()
                    .enumerate()
                    .filter_map(|(index, result)| result.is_none().then_some(index))
                    .collect()
            };
            for index in missing {
                self.record_slot_at(
                    index,
                    ToolStatus::Failed,
                    Some(ToolResultError::Execution),
                    "[gev: tool result missing at drain]".into(),
                    None,
                    ArtifactStatus::None,
                    None,
                    Some(outcomes),
                );
            }
            return self.commit_native_batch(outcomes);
        }
        PollEnd::Running
    }

    fn prepare_native_segment(&mut self, outcomes: &mut Vec<Outcome>) {
        let batch = self.pending_batch.as_ref().unwrap();
        let start = batch.next_slot;
        let end = batch.calls()[start..]
            .iter()
            .position(|call| self.advertised_tools.edit && call.name == EDIT_TOOL_NAME)
            .map_or(batch.slots.len(), |offset| start + offset);
        self.pending_batch.as_mut().unwrap().next_slot = end;
        for index in start..end {
            let (execution, name, args) = {
                let batch = self.pending_batch.as_ref().unwrap();
                let call = &batch.calls()[index];
                (
                    batch.slots[index].execution,
                    call.name.clone(),
                    call.decoded_arguments.clone(),
                )
            };
            if name == SCHEDULE_TOOL_NAME {
                match args {
                    Ok(NativeArguments::Schedule(args))
                        if self.advertised_tools.schedule
                            && args.requires_shell()
                            && (!self.advertised_tools.shell || self.exec_scope.is_none()) =>
                    {
                        self.record_schedule_outcome(
                            index,
                            ToolStatus::Refused,
                            ToolResultError::Execution,
                            "scheduling a command or agent turn requires SHELL and a resolved shell",
                            outcomes,
                        );
                    }
                    Ok(NativeArguments::Schedule(args)) if self.advertised_tools.schedule => {
                        self.pending_batch
                            .as_mut()
                            .unwrap()
                            .schedule_queue
                            .push_back((index, args));
                    }
                    _ if !self.advertised_tools.schedule => self.record_schedule_outcome(
                        index,
                        ToolStatus::Refused,
                        ToolResultError::UnknownTool,
                        "schedule was not advertised on this request",
                        outcomes,
                    ),
                    Err(error) => self.record_schedule_outcome(
                        index,
                        ToolStatus::Refused,
                        ToolResultError::InvalidArguments,
                        &error.to_string(),
                        outcomes,
                    ),
                    Ok(_) => self.record_schedule_outcome(
                        index,
                        ToolStatus::Refused,
                        ToolResultError::InvalidArguments,
                        "invalid schedule arguments",
                        outcomes,
                    ),
                }
                continue;
            }
            if name != SHELL_TOOL_NAME || !self.advertised_tools.shell {
                let error = self.diagnostic_field(&name, 128).text;
                self.record_slot_at(
                    index,
                    ToolStatus::Refused,
                    Some(ToolResultError::UnknownTool),
                    format!("[gev: {error} was not advertised on this request]"),
                    None,
                    ArtifactStatus::None,
                    None,
                    Some(outcomes),
                );
                continue;
            }
            let prepared = match args {
                Ok(NativeArguments::Shell(args)) => self
                    .prepare_native_execution(execution, args)
                    .map_err(|reason| (ToolResultError::Preparation, reason)),
                Ok(_) => Err((ToolResultError::UnknownTool, "invalid shell tool".into())),
                Err(error) => {
                    let kind = match &error {
                        CallArgumentError::InvalidArguments(_) => ToolResultError::InvalidArguments,
                        CallArgumentError::UnknownTool(_) => ToolResultError::UnknownTool,
                    };
                    Err((kind, error.to_string()))
                }
            };
            match prepared {
                Ok((request, executor)) => {
                    let batch = self.pending_batch.as_mut().unwrap();
                    batch.states[index] = SlotState::Prepared { request, executor };
                    batch.queue.push_back(index);
                }
                Err((kind, reason)) => {
                    self.refuse_slot(index, kind, reason, outcomes);
                }
            }
        }
    }

    fn settle_edit_barrier(&mut self, outcomes: &mut Vec<Outcome>) {
        let batch = self.pending_batch.as_mut().unwrap();
        let index = batch.next_slot;
        batch.next_slot += 1;
        let origin = batch.origin.clone();
        let batch_id = batch.batch_id;
        let tracking = std::mem::replace(&mut batch.file_tracking, BatchFileTracking::Pending);
        let segment = batch.shell_segment_ordinal;
        self.emit_file_changes(&origin, batch_id, segment, tracking, outcomes);

        // A joined worker, including one from this batch, can still own
        // custody. Refresh so reclaimed and explicitly abandoned rows release
        // the fence, then refuse any write while custody remains unresolved.
        self.refresh_custody_hold();
        let mut range_details = None;
        let mut batch_report = None;
        let mut create_report = None;
        let call = &self.pending_batch.as_ref().unwrap().calls()[index];
        let (status, error, text) = if self.execution_active() {
            let text = match &call.decoded_arguments {
                Ok(NativeArguments::Edit(EditArguments::Files(files))) => {
                    let report = BatchReport::custody_refusal(files);
                    let text = report.text();
                    batch_report = Some(report);
                    text
                }
                Ok(NativeArguments::Edit(EditArguments::Create(create))) => {
                    let report = BatchReport::create_custody_refusal(&create.path);
                    let text = report.text();
                    create_report = Some(report);
                    text
                }
                _ => crate::edit::bounded_refusal(
                    "Edit refused because earlier shell custody or cleanup is unresolved.",
                ),
            };
            (ToolStatus::Refused, Some(ToolResultError::Custody), text)
        } else {
            match &call.decoded_arguments {
                Ok(NativeArguments::Edit(EditArguments::Exact(args))) => {
                    match args.apply(Some(&self.worktree_dir())) {
                        Ok(applied) => {
                            let message = applied.message(&args.path, args.edits.len());
                            let path = args.path.clone();
                            let replacement_count = Some(args.edits.len());
                            self.record_applied_edit(
                                index,
                                &applied,
                                EditWrite {
                                    supplied_path: &path,
                                    replacement_count,
                                    range_details: None,
                                    file_index: None,
                                    created: false,
                                },
                                outcomes,
                            );
                            (ToolStatus::Succeeded, None, message)
                        }
                        Err(reason) => (
                            ToolStatus::Refused,
                            Some(ToolResultError::Execution),
                            reason,
                        ),
                    }
                }
                Ok(NativeArguments::Edit(EditArguments::Files(files))) => {
                    // Recording a commit mutably borrows the session that
                    // owns the decoded provider call.
                    let files = files.clone();
                    let report = crate::edit::apply_batch(
                        &files,
                        Some(&self.worktree_dir()),
                        |file_index, edit, applied| {
                            self.record_applied_edit(
                                index,
                                applied,
                                EditWrite {
                                    supplied_path: &edit.path,
                                    replacement_count: Some(edit.edits.len()),
                                    range_details: None,
                                    file_index: Some(file_index),
                                    created: false,
                                },
                                outcomes,
                            );
                        },
                    );
                    let status = report.status();
                    let text = report.text();
                    batch_report = Some(report);
                    (
                        status,
                        (status != ToolStatus::Succeeded).then_some(ToolResultError::Execution),
                        text,
                    )
                }
                Ok(NativeArguments::Edit(EditArguments::Create(args))) => {
                    let (report, applied) = args.apply(Some(&self.worktree_dir()));
                    if let Some(applied) = applied {
                        let path = args.path.clone();
                        self.record_applied_edit(
                            index,
                            &applied,
                            EditWrite {
                                supplied_path: &path,
                                replacement_count: None,
                                range_details: None,
                                file_index: Some(1),
                                created: true,
                            },
                            outcomes,
                        );
                    }
                    let status = report.status();
                    let text = report.text();
                    create_report = Some(report);
                    (
                        status,
                        (status != ToolStatus::Succeeded).then_some(ToolResultError::Execution),
                        text,
                    )
                }
                Ok(NativeArguments::Edit(EditArguments::Range(args))) => {
                    use crate::client::RangeOperation;
                    let path = match &args.operation {
                        RangeOperation::Move { destination, .. }
                        | RangeOperation::Copy { destination, .. } => &destination.path,
                        _ => &args.source.path,
                    }
                    .clone();
                    let RangeOutcome { result, details } = args.apply(Some(&self.worktree_dir()));
                    range_details = Some(details);
                    match result {
                        Ok(success) => {
                            if let Some(applied) = &success.applied {
                                self.record_applied_edit(
                                    index,
                                    applied,
                                    EditWrite {
                                        supplied_path: &path,
                                        replacement_count: None,
                                        range_details: range_details.as_ref(),
                                        file_index: None,
                                        created: false,
                                    },
                                    outcomes,
                                );
                            }
                            (ToolStatus::Succeeded, None, success.message)
                        }
                        Err(reason) => (
                            ToolStatus::Refused,
                            Some(ToolResultError::Execution),
                            reason,
                        ),
                    }
                }
                Err(error) => (
                    ToolStatus::Refused,
                    Some(ToolResultError::InvalidArguments),
                    error.to_string(),
                ),
                Ok(_) => (
                    ToolStatus::Refused,
                    Some(ToolResultError::InvalidArguments),
                    crate::edit::bounded_refusal("Invalid edit arguments."),
                ),
            }
        };
        self.record_slot_at(
            index,
            status,
            error,
            text,
            None,
            ArtifactStatus::None,
            batch_report
                .as_ref()
                .map(EditResultDetails::Batch)
                .or_else(|| create_report.as_ref().map(EditResultDetails::Create))
                .or_else(|| range_details.as_ref().map(EditResultDetails::Range)),
            Some(outcomes),
        );
    }

    fn record_applied_edit(
        &mut self,
        index: usize,
        applied: &AppliedEdit,
        write: EditWrite<'_>,
        outcomes: &mut Vec<Outcome>,
    ) {
        let batch = self.pending_batch.as_mut().unwrap();
        batch.edit_committed = true;
        let call = &batch.calls()[index];
        let EditWrite {
            supplied_path,
            replacement_count,
            range_details,
            file_index,
            created,
        } = write;
        // Always build the A3 unified-hunk evidence so the live display can
        // use it even when recording is off; never re-read the file here.
        let supplied = Path::new(supplied_path);
        let evidence = if created {
            applied.creation_evidence(supplied)
        } else {
            applied.evidence(supplied, true)
        };
        let source = FileChangeSource::DirectEdit;
        if let Some(log) = &self.log {
            let invocation = batch.slots[index].invocation;
            let turn = batch.origin.turn;
            let request = batch.origin.request;
            let write_ordinal = file_index.unwrap_or(1);
            let name = format!("t{turn}-r{request}-i{}-w{write_ordinal}.diff", invocation.0);
            let mut fields = serde_json::json!({
                "source": source,
                "batch_id": batch.batch_id,
                "turn_id": turn,
                "request_id": request,
                "ordinal": call.ordinal,
                "provider_index": call.provider_index,
                "provider_call_id": call.provider_call_id,
                "invocation_id": invocation,
                "write_ordinal": write_ordinal,
                "supplied_path": supplied_path,
                "resolved_path": applied.path.to_string_lossy(),
                "added_lines": evidence.added_lines,
                "removed_lines": evidence.removed_lines,
                "before_bytes": applied.before.len(),
                "after_bytes": applied.after.len(),
                "before_sha256": (!created).then(|| ailog::sha256_hex(&applied.before)),
                "after_sha256": ailog::sha256_hex(&applied.after),
            });
            if let Some(count) = replacement_count {
                fields["replacement_count"] = count.into();
            }
            if let Some(details) = range_details {
                fields["range_edit"] = serde_json::json!(details);
            }
            if let Some(file_index) = file_index {
                fields["role"] = if created { "create" } else { "replace" }.into();
                fields["file_index"] = file_index.into();
                fields["before_lines"] = crate::edit::count_lines(&applied.before).into();
                fields["after_lines"] = crate::edit::count_lines(&applied.after).into();
            }
            if created {
                fields["before_exists"] = false.into();
            }
            log.edit_applied(turn, &name, fields, evidence.diff.as_deref());
        }
        let files = vec![FileChange {
            path: crate::edit::summary_path(supplied_path),
            classification: if created {
                FileChangeClassification::Created
            } else {
                FileChangeClassification::Modified
            },
            added_lines: evidence.added_lines as u64,
            removed_lines: evidence.removed_lines as u64,
            binary: false,
        }];
        let direct_diff = Some(
            match ailog::scrub_diff_preview(&self.secrets, evidence.diff.as_deref()) {
                Ok(text) => DirectEditDiff::Available(text),
                Err("redacted") => DirectEditDiff::Redacted,
                Err("omitted_size") => DirectEditDiff::OmittedSize,
                Err(_) => DirectEditDiff::UnsafeToScrub,
            },
        );
        self.segments.record_file_changes(source, files.clone());
        outcomes.push(Outcome::FileChanges {
            source,
            shell_segment_ordinal: None,
            batch_id: batch.batch_id,
            turn_id: batch.origin.turn,
            request_id: batch.origin.request,
            files,
            direct_diff,
        });
    }

    pub(super) fn poll_schedule_result(&mut self, outcomes: &mut Vec<Outcome>) {
        if let Some(in_flight) = &self.schedule_in_flight {
            let result = match in_flight.result.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(ScheduleError::Unconfirmed(
                    "the submission worker closed".into(),
                )),
            };
            let slot = self
                .schedule_in_flight
                .take()
                .and_then(|submission| submission.slot);
            if let Some(slot) = slot {
                match result {
                    Ok(receipt) => {
                        let text = serde_json::json!({"job_id": receipt.job_id}).to_string();
                        self.record_slot_at(slot, ToolStatus::Succeeded, None, text, None, ArtifactStatus::None, None, Some(outcomes));
                        if let Some(log) = &self.log {
                            let turn = self.active_turn.unwrap_or(self.turn_seq);
                            log.native_activity(
                                turn,
                                "job_scheduled",
                                &serde_json::json!({
                                    "turn_id": turn,
                                    "job_id": receipt.job_id,
                                }),
                            );
                        }
                        outcomes.push(Outcome::ScheduleAccepted(receipt));
                    }
                    Err(ScheduleError::Failed(reason)) => self.record_schedule_outcome(
                        slot, ToolStatus::Failed, ToolResultError::Execution, &reason, outcomes,
                    ),
                    Err(ScheduleError::Unconfirmed(reason)) => self.record_schedule_outcome(
                        slot, ToolStatus::Failed, ToolResultError::Execution,
                        &format!("outcome unconfirmed. Check `gev jobs` before requesting another submission ({reason})"), outcomes,
                    ),
                }
            } else {
                // The cancelled slot is already terminal. Report late outcomes
                // to the host without attaching them to a subsequent turn.
                match result {
                    Ok(receipt) => outcomes.push(Outcome::ScheduleAccepted(receipt)),
                    Err(ScheduleError::Unconfirmed(reason)) => {
                        let reason = self.diagnostic_field(&reason, 512).text;
                        outcomes.push(Outcome::Notice(format!(
                            "Cancelled schedule submission outcome unconfirmed. Check `gev jobs` before requesting another submission ({reason})"
                        )));
                    }
                    Err(ScheduleError::Failed(_)) => {}
                }
            }
        }
    }

    fn advance_schedule(&mut self, outcomes: &mut Vec<Outcome>) {
        if self.schedule_in_flight.is_some() {
            return;
        }
        let Some((slot, request)) = self
            .pending_batch
            .as_mut()
            .unwrap()
            .schedule_queue
            .pop_front()
        else {
            return;
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let submit = self
            .schedule_submitter
            .as_ref()
            .expect("schedule was advertised");
        let origin_session_id = self.log.as_ref().map(|log| log.session_id().to_string());
        match submit(request, origin_session_id, cancelled.clone()) {
            Ok(result) => {
                self.schedule_in_flight = Some(ScheduleInFlight {
                    slot: Some(slot),
                    result,
                    cancelled,
                })
            }
            Err(error) => self.record_schedule_outcome(
                slot,
                ToolStatus::Failed,
                ToolResultError::Execution,
                &format!("could not start submission worker: {error}"),
                outcomes,
            ),
        }
    }

    fn record_schedule_outcome(
        &mut self,
        slot: usize,
        status: ToolStatus,
        error: ToolResultError,
        reason: &str,
        outcomes: &mut Vec<Outcome>,
    ) {
        let reason = self.diagnostic_field(reason, 512).text;
        self.record_slot_at(
            slot,
            status,
            Some(error),
            format!("[gev schedule: {reason}]"),
            None,
            ArtifactStatus::None,
            None,
            Some(outcomes),
        );
    }

    fn earlier_batch_custody_outstanding(&self, origin: &RequestOrigin) -> bool {
        self.executor.as_ref().is_some_and(exec::executor_failed)
            || !self.transferred.is_empty()
            || self.held_custody.iter().any(|item| {
                (item.origin.turn, item.origin.request) != (origin.turn, origin.request)
            })
            || self.exec_unconfirmed.iter().any(|item| {
                (item.origin.turn, item.origin.request) != (origin.turn, origin.request)
            })
    }

    fn refuse_slot(
        &mut self,
        index: usize,
        error: ToolResultError,
        refusal: String,
        outcomes: &mut Vec<Outcome>,
    ) {
        let reason = self.diagnostic_field(&refusal, 1024).text;
        let text = format!("[gev shell: execution refused — {reason}; nothing ran]");
        let (execution, invocation, origin) = {
            let batch = self.pending_batch.as_ref().expect("active batch");
            (
                batch.slots[index].execution,
                batch.slots[index].invocation,
                batch.origin.clone(),
            )
        };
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
        self.record_slot_at(
            index,
            ToolStatus::Refused,
            Some(error),
            text,
            None,
            ArtifactStatus::None,
            None,
            Some(outcomes),
        );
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
        let secrets = if self.protect_shell_credentials {
            self.secrets.snapshot()
        } else {
            Vec::new()
        };
        let contains_key = |text: &str| secrets.iter().any(|secret| text.contains(secret));
        if contains_key(&args.command)
            || contains_key(&cwd.to_string_lossy())
            || contains_key(&scope.shell.executable.to_string_lossy())
        {
            return Err("shell execution inputs contain a provider credential".into());
        }
        validate_cwd(args.cwd.as_deref(), &scope.base_cwd, &cwd)?;
        let timeout = args.timeout_s.unwrap_or(
            self.turn_config
                .as_ref()
                .map(|cfg| cfg.shell_timeout_seconds)
                .unwrap_or(crate::client::DEFAULT_SHELL_TIMEOUT_SECONDS),
        );
        let mut env = scope.child_environment(
            self.turn_config
                .as_ref()
                .map(|cfg| cfg.api_key_env.as_str()),
        );
        if !secrets.is_empty() {
            env.retain(|(name, value)| {
                !contains_key(&name.to_string_lossy()) && !contains_key(&value.to_string_lossy())
            });
        }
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
        let spill = if self.protect_shell_credentials {
            None
        } else {
            self.spool.handle_for(execution_id)
        };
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
        let names: Vec<OsString> = self
            .turn_config
            .as_ref()
            .map(|cfg| cfg.api_key_env.trim())
            .filter(|name| !name.is_empty())
            .map(OsString::from)
            .into_iter()
            .collect();
        let allowlist = self
            .shell_env_allow
            .as_deref()
            .or_else(|| {
                self.turn_config
                    .as_ref()
                    .map(|cfg| cfg.shell_env_allow.as_slice())
            })
            .unwrap_or(&[]);
        let source = exec::filter_secret_environment(&source, allowlist, &names);
        let source = exec::sanitize_environment(&source);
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
        let Some(index) = self
            .pending_batch
            .as_ref()
            .and_then(|batch| batch.slots.iter().position(|slot| slot.execution == execution))
        else {
            return;
        };
        if self
            .pending_batch
            .as_ref()
            .is_some_and(|batch| batch.results[index].is_some())
        {
            return;
        }
        let error = (status == ToolStatus::Failed).then_some(ToolResultError::Execution);
        self.record_slot_at(
            index,
            status,
            error,
            text,
            artifact,
            artifact_status,
            None,
            Some(outcomes),
        );
    }

    fn record_slot_at(
        &mut self,
        index: usize,
        status: ToolStatus,
        error: Option<ToolResultError>,
        text: String,
        artifact: Option<ArtifactReference>,
        artifact_status: ArtifactStatus,
        edit_details: Option<EditResultDetails<'_>>,
        outcomes: Option<&mut Vec<Outcome>>,
    ) -> bool {
        let limits = self
            .turn_config
            .as_ref()
            .map(|cfg| OutputLimits::configured(cfg.max_inline_output_bytes, cfg.max_inline_output_lines))
            .unwrap_or_default();
        let is_shell = self.pending_batch.as_ref().expect("active batch").calls()[index].name
            == SHELL_TOOL_NAME;
        let text = if is_shell {
            bounded_result(text, limits)
        } else {
            text
        };
        let log = self.log.clone();
        if self
            .pending_batch
            .as_ref()
            .expect("active batch")
            .results[index]
            .is_some()
        {
            return false;
        }
        if self.turn_summary_active {
            self.turn_summary.tool_calls = self.turn_summary.tool_calls.saturating_add(1);
            if status != ToolStatus::Succeeded {
                self.turn_summary.tool_failures =
                    self.turn_summary.tool_failures.saturating_add(1);
            }
        }
        let batch = self.pending_batch.as_mut().expect("active batch");
        let invocation = batch.slots[index].invocation;
        let execution = batch.slots[index].execution;
        let provider_call_id = batch.calls()[index].provider_call_id.clone();
        let ordinal = batch.calls()[index].ordinal;
        let provider_index = batch.calls()[index].provider_index;
        let result = ToolResult {
            invocation_id: invocation,
            provider_call_id: provider_call_id.clone(),
            status,
            bounded_text: text,
            error,
            artifact,
        };
        if let Some(log) = &log {
            let mut payload = serde_json::json!({
                "turn_id": batch.origin.turn,
                "request_id": batch.origin.request,
                "ordinal": ordinal,
                "provider_index": provider_index,
                "provider_call_id": provider_call_id,
                "invocation_id": invocation,
                "execution_id": execution.0,
                "status": status,
                "error_kind": error,
                "artifact_status": artifact_status.as_str(),
            });
            let call = &batch.calls()[index];
            if call.name == EDIT_TOOL_NAME {
                payload["tool"] = EDIT_TOOL_NAME.into();
                payload["batch_id"] = batch.batch_id.into();
                let refusal = match error {
                    Some(ToolResultError::InvalidArguments) => RangeDetails::refused_call(call, "schema"),
                    Some(ToolResultError::Custody) => RangeDetails::refused_call(call, "custody"),
                    _ => None,
                };
                match edit_details {
                    Some(EditResultDetails::Batch(report)) => {
                        payload["batch_edit"] = serde_json::json!(report);
                    }
                    Some(EditResultDetails::Create(report)) => {
                        payload["create_edit"] = serde_json::json!(report);
                    }
                    Some(EditResultDetails::Range(details)) => {
                        payload["range_edit"] = serde_json::json!(details);
                    }
                    None => {
                        if let Some(details) = refusal {
                            payload["range_edit"] = serde_json::json!(details);
                        }
                    }
                }
            }
            if let Some(artifact) = &result.artifact {
                payload["artifact"] = serde_json::json!(artifact);
            }
            log.native_activity(batch.origin.turn, "native_result", &payload);
        }
        if let Some(outcomes) = outcomes {
            outcomes.push(Outcome::NativeToolSettled {
                invocation_id: invocation,
                execution_id: execution,
                status,
            });
        }
        batch.results[index] = Some(result);
        batch.states[index] = SlotState::Done;
        true
    }

    pub(super) fn cancel_native_batch(&mut self) {
        if let Some(submission) = &mut self.schedule_in_flight {
            submission.abandon();
        }
        self.tool_trims.fail_dispatch();
        let Some(batch) = self.pending_batch.take() else {
            return;
        };
        let origin = batch.origin.clone();
        for (slot, call) in batch.slots.iter().zip(batch.calls()) {
            if call.name == SHELL_TOOL_NAME {
                self.spool.cancel_execution(slot.execution);
            }
        }
        let count = batch.slots.len();
        self.pending_batch = Some(batch);
        let missing: Vec<usize> = {
            let batch = self.pending_batch.as_ref().unwrap();
            batch
                .results
                .iter()
                .enumerate()
                .filter_map(|(index, result)| result.is_none().then_some(index))
                .collect()
        };
        for index in missing {
            let tool = match self.pending_batch.as_ref().unwrap().calls()[index]
                .name
                .as_str()
            {
                SHELL_TOOL_NAME => SHELL_TOOL_NAME,
                SCHEDULE_TOOL_NAME => SCHEDULE_TOOL_NAME,
                EDIT_TOOL_NAME => EDIT_TOOL_NAME,
                _ => "tool",
            };
            self.record_slot_at(
                index,
                ToolStatus::Cancelled,
                None,
                format!("[gev {tool}: invocation cancelled]"),
                None,
                ArtifactStatus::OmittedCancelled,
                None,
                None,
            );
        }
        let batch = self.pending_batch.take().expect("cancelled batch");
        if batch.edit_committed {
            // A write already happened. Preserve the complete exchange for
            // later replay, with terminal cancellation results for pending slots.
            let results = batch.results.into_iter().map(Option::unwrap).collect();
            self.history
                .extend([batch.assistant, Message::tool_results(results)]);
        }
        self.record_batch(&origin, count, "cancelled");
    }

    fn commit_native_batch(&mut self, outcomes: &mut Vec<Outcome>) -> PollEnd {
        let batch = self.pending_batch.take().expect("drained batch");
        let batch_id = batch.batch_id;
        let file_tracking = batch.file_tracking;
        let segment_close = batch.segment_close;
        let results: Vec<ToolResult> = batch
            .results
            .into_iter()
            .map(|result| result.expect("every slot has a result at drain"))
            .collect();
        let result_links: Vec<(InvocationId, String)> = results
            .iter()
            .map(|result| (result.invocation_id, result.provider_call_id.clone()))
            .collect();
        let results = Message::tool_results(results);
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
        let assistant_index = self.history.len();
        self.history.extend([batch.assistant, results]);
        self.emit_file_changes(&batch.origin, batch_id, batch.shell_segment_ordinal, file_tracking, outcomes);
        if let Some(close) = segment_close {
            self.finish_segment_close(close, Some(assistant_index), outcomes);
        }
        let assistant_text = match &self.history[assistant_index] {
            Message::Assistant {
                text: Some(text), ..
            } => text.clone(),
            _ => String::new(),
        };
        self.resolve_tool_result_trims(&assistant_text, Some(assistant_index), outcomes);
        self.absorb_context_detection();
        let cfg = self
            .turn_config
            .clone()
            .expect("committed turn");
        let outbound = match self.build_outbound(&cfg, self.advertised_tools, [], ProjectionMode::Normal) {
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
        self.record_projection(&outbound, outcomes);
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
                self.dispatch_with(key, outbound, &consumes, false);
                PollEnd::Redispatched
            }
            Err(refusal) => self.native_error(&mid_turn_refusal_text(refusal), outcomes),
        }
    }

    fn emit_file_changes(
        &mut self,
        origin: &RequestOrigin,
        batch_id: u64,
        shell_segment_ordinal: u64,
        tracking: BatchFileTracking,
        outcomes: &mut Vec<Outcome>,
    ) {
        let BatchFileTracking::Active(before) = tracking else {
            return;
        };
        let Some(after) = Snapshot::capture(&self.worktree_dir()) else {
            return;
        };
        let files = match after.changes_since(&before) {
            Ok(files) => files,
            Err(reason) => {
                if let Some(log) = &self.log {
                    log.native_activity(origin.turn, "file_observation_unavailable", &serde_json::json!({
                        "source": FileChangeSource::ObservedWorktree,
                        "shell_segment_ordinal": shell_segment_ordinal,
                        "batch_id": batch_id,
                        "turn_id": origin.turn,
                        "request_id": origin.request,
                        "reason": reason.reason(),
                    }));
                }
                return;
            }
        };
        if files.is_empty() {
            return;
        }
        let source = FileChangeSource::ObservedWorktree;
        if let Some(log) = &self.log {
            let payload = serde_json::json!({
                "source": source,
                "shell_segment_ordinal": shell_segment_ordinal,
                "batch_id": batch_id,
                "turn_id": origin.turn,
                "request_id": origin.request,
                "files": &files,
            });
            log.native_activity(origin.turn, "file_changes", &payload);
        }
        self.segments.record_file_changes(source, files.clone());
        outcomes.push(Outcome::FileChanges {
            source,
            shell_segment_ordinal: Some(shell_segment_ordinal),
            batch_id,
            turn_id: origin.turn,
            request_id: origin.request,
            files,
            direct_diff: None,
        });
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


/// Recognize a bare tool invocation printed as text. Prose, fences and
/// other tools remain ordinary answers.
fn textual_tool_call(text: &str) -> Option<&'static str> {
    let value: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    let object = value.as_object()?;
    if object.len() != 2 {
        return None;
    }
    let arguments = object.get("arguments")?.as_object()?;
    match object.get("name")?.as_str()? {
        SHELL_TOOL_NAME
            if arguments
                .get("command")?
                .as_str()
                .is_some_and(|cmd| !cmd.trim().is_empty()) =>
        {
            Some(SHELL_TOOL_NAME)
        }
        EDIT_TOOL_NAME if arguments.contains_key("path") && arguments.contains_key("edits") => {
            Some(EDIT_TOOL_NAME)
        }
        _ => None,
    }
}

/// The arguments object of a validated textual shell call, as JSON.
fn textual_shell_arguments(text: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    value.get("arguments").map(|arguments| arguments.to_string())
}

/// Loop breaker: three or more identical consecutive shell
/// refusals at the history tail earn a trailing note naming the
/// repetition. Derived from history, so it clears itself as soon
/// as the model changes the call. (Ollama 0.8B sent the same
/// refused cwd four times, 2026-12-28.)
fn repeated_refusal_note(history: &[Message]) -> Option<String> {
    let mut refusals: Vec<&str> = Vec::new();
    for message in history.iter().rev() {
        match message {
            Message::ToolResults(results) => {
                for result in results.iter().rev() {
                    if result.bounded_text.starts_with("[gev shell: execution refused") {
                        refusals.push(&result.bounded_text);
                    } else {
                        return refusal_note(&refusals);
                    }
                }
            }
            Message::Assistant { .. } => continue,
            _ => break,
        }
    }
    refusal_note(&refusals)
}

fn refusal_note(refusals: &[&str]) -> Option<String> {
    let first = refusals.first()?;
    let count = refusals.iter().take_while(|text| *text == first).count();
    if count < 3 {
        return None;
    }
    Some(format!(
        "[system note] The same shell call has been refused {count} times for the same reason and nothing ran. Do not send it again unchanged: change the call to fix the reason above (for example omit cwd, or create the folder first), or stop and answer with what is blocking you."
    ))
}


/// Refuse a model-supplied cwd that cannot run, with the fault and
/// the fix named: an opaque spawn error (Win32 267) left a small
/// model varying the command for 59 rounds while the broken
/// argument stayed. Omitted/empty cwd always runs in the base.
fn validate_cwd(raw: Option<&str>, base: &Path, resolved: &Path) -> Result<(), String> {
    let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
        return Ok(());
    };
    if resolved.is_dir() {
        return Ok(());
    }
    let fault = if resolved.exists() {
        format!("cwd '{raw}' is a file, not a directory")
    } else {
        format!("cwd '{raw}' does not exist")
    };
    // A simple relative path gets the concrete repair spelled
    // out: small models do not derive "create it first" from the
    // abstract instruction (Ollama 0.8B study, 2026-12-28).
    let repair = if !resolved.exists()
        && !raw.starts_with(['/', '\\', '~'])
        && !raw.contains("..")
        && !raw.contains(':')
    {
        format!(" To create it first, run `mkdir -p {raw}` without cwd, then retry.")
    } else {
        String::new()
    };
    Err(format!(
        "{fault} (resolved to {}). Omit cwd to run in {}, or pass an existing directory relative to it. Do not repeat the folder in both cwd and the command path.{repair}",
        resolved.display(),
        base.display()
    ))
}


#[cfg(test)]
mod tests {
    #[cfg(any(windows, unix))]
    #[test]
    fn first_shell_scope_uses_pinned_allowlist_after_config_switch() {
        use std::ffi::OsString;

        let mut session = Session::new();
        let mut a = AiConfig::default();
        a.api_key_env = String::new();
        a.shell_env_allow = vec!["GEV_TEST_PINNED_TOKEN".to_string()];
        let mut b = a.clone();
        b.shell_env_allow = vec!["GEV_TEST_SWITCHED_TOKEN".to_string()];
        session.set_config(a);
        session.set_config(b.clone());
        assert_eq!(
            session.shell_env_allow(),
            Some(&["GEV_TEST_PINNED_TOKEN".to_string()][..]),
            "the first config pins the session allowlist"
        );
        // A config switch before any shell execution leaves this turn on B,
        // while the session's pinned allowlist still comes from A.
        session.turn_config = Some(b);
        let mut env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        env.push((
            OsString::from("GEV_TEST_PINNED_TOKEN"),
            OsString::from("pinned"),
        ));
        env.push((
            OsString::from("GEV_TEST_SWITCHED_TOKEN"),
            OsString::from("switched"),
        ));
        session.execution_environment = Some(env);
        let scope = session.resolve_default_scope().expect("scope resolves");
        let names: Vec<String> = scope
            .env
            .iter()
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().any(|name| name == "GEV_TEST_PINNED_TOKEN"),
            "profile A allowlist restored its token: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name == "GEV_TEST_SWITCHED_TOKEN"),
            "profile B allowlist is not applied to the first shell scope: {names:?}"
        );
    }

    #[test]
    fn textual_shell_call_detection_is_strict() {
        // The qwen2.5-coder/Ollama shape: bare JSON, nothing else.
        assert_eq!(
            super::textual_tool_call(
                "{\"name\": \"shell\", \"arguments\": {\"command\": \"mkdir demo_project\"}}"
            ),
            Some(super::SHELL_TOOL_NAME)
        );
        // Prose, fences, other tools and extra keys do not match.
        assert!(super::textual_tool_call("Here is the call: {\"name\": \"shell\"}").is_none());
        assert!(super::textual_tool_call(
            "```json\n{\"name\": \"shell\", \"arguments\": {\"command\": \"ls\"}}\n```"
        )
        .is_none());
        assert!(super::textual_tool_call(
            "{\"name\": \"other\", \"arguments\": {\"command\": \"ls\"}}"
        )
        .is_none());
        assert!(super::textual_tool_call(
            "{\"name\": \"shell\", \"arguments\": {\"command\": \"ls\"}, \"note\": \"hi\"}"
        )
        .is_none());
        assert!(super::textual_tool_call("just an answer").is_none());
    }

    #[test]
    fn repeated_refusal_note_needs_three_identical() {
        let refusal = "[gev shell: execution refused \u{2014} cwd 'x' does not exist; nothing ran]";
        let mk = |text: &str| {
            super::Message::tool_results(vec![super::ToolResult {
                provider_call_id: "c".into(),
                invocation_id: super::InvocationId(1),
                bounded_text: text.into(),
                artifact: None,
                status: super::ToolStatus::Refused,
                error: None,
            }])
        };
        let two = vec![mk(refusal), mk(refusal)];
        assert!(super::repeated_refusal_note(&two).is_none());
        let three = vec![mk(refusal), mk(refusal), mk(refusal)];
        let note = super::repeated_refusal_note(&three).unwrap();
        assert!(note.contains("refused 3 times"), "{note}");
        // A different latest result clears it.
        let mut cleared = three.clone();
        cleared.push(mk("[gev executed: bash, cwd /tmp, exited 0]"));
        assert!(super::repeated_refusal_note(&cleared).is_none());
    }

    #[test]
    fn validate_cwd_names_the_fault_and_the_fix() {
        let base = std::env::temp_dir();
        // Omitted and empty always pass; an existing dir passes.
        assert!(super::validate_cwd(None, &base, &base).is_ok());
        assert!(super::validate_cwd(Some(""), &base, &base).is_ok());
        assert!(super::validate_cwd(Some("."), &base, &base).is_ok());
        // The Ollama-study trap: hallucinated POSIX home.
        let resolved = base.join("home/user/code");
        let err = super::validate_cwd(Some("/home/user/code"), &base, &resolved)
            .unwrap_err();
        assert!(err.contains("cwd '/home/user/code' does not exist"), "{err}");
        assert!(err.contains("Omit cwd to run in"), "{err}");
        assert!(!err.contains("mkdir"), "{err}");
        let resolved = base.join("demo_project");
        let err = super::validate_cwd(Some("demo_project"), &base, &resolved)
            .unwrap_err();
        assert!(err.contains("run `mkdir -p demo_project` without cwd"), "{err}");
        // A file is not a directory.
        let file = base.join(format!("gev-cwd-test-{}", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        let err = super::validate_cwd(Some("f"), &base, &file).unwrap_err();
        assert!(err.contains("is a file, not a directory"), "{err}");
        let _ = std::fs::remove_file(&file);
    }

    use super::*;

    fn result(id: &str, text: &str) -> ToolResult {
        ToolResult {
            provider_call_id: id.to_string(),
            invocation_id: crate::client::InvocationId(1),
            status: crate::client::ToolStatus::Succeeded,
            error: None,
            bounded_text: text.to_string(),
            artifact: None,
        }
    }

    fn call(id: &str) -> NativeCall {
        NativeCall {
            provider_call_id: id.to_string(),
            name: "shell".to_string(),
            arguments_json: "{}".to_string(),
            ordinal: 0,
            provider_index: 0,
            extras: serde_json::Map::new(),
            function_extras: serde_json::Map::new(),
            decoded_arguments: Err(CallArgumentError::InvalidArguments("fixture".to_string())),
        }
    }

    #[test]
    fn request_trimming_preserves_the_immediate_edit_diagnostic() {
        let mut edit = call("edit-id");
        edit.name = EDIT_TOOL_NAME.into();
        let diagnostic = "complete edit diagnostic\n".repeat(100);
        let make_projection = || Projection {
            messages: vec![
                Message::system("sys"),
                Message::user("edit"),
                Message::assistant(None, None, vec![edit.clone(), call("shell-id")]),
                Message::tool_results(vec![
                    result("edit-id", &diagnostic),
                    result("shell-id", &"s".repeat(MAX_REQUEST_BYTES)),
                ]),
            ],
            pinned: vec![true, true, false, false],
        };
        let cfg = AiConfig::default();
        let (normal, normal_summary) =
            trim_to_fit(&cfg, NativeTools::default(), make_projection()).unwrap();
        let (recovery, recovery_summary) = forced_recovery_shorten(make_projection());
        for (projection, summary) in [(normal, normal_summary), (recovery, recovery_summary)] {
            let Message::ToolResults(results) = &projection.messages[3] else {
                panic!("the immediate tool results disappeared");
            };
            assert_eq!(results[0].bounded_text, diagnostic);
            assert!(results[1].bounded_text.ends_with(SHORTENED_OUTPUT));
            assert_eq!(summary.shortened_results, 1);
        }
        let mut session = Session::new();
        session.history = make_projection().messages;
        let policy = segments::SegmentPolicy::from_config(&cfg);
        assert!(session.tool_result_is_trim_bypassed(3, "edit-id", &policy));
        assert!(!session.tool_result_is_trim_bypassed(3, "shell-id", &policy));
    }

    #[test]
    fn exchange_ranges_skip_users_and_pinned_tool_batches() {
        let messages = vec![
            Message::system("sys"),
            Message::user("U1"),
            Message::assistant(None, None, vec![call("pinned_call")]),
            Message::tool_results(vec![result("pinned_call", "PINNED")]),
            Message::user("U2"),
            Message::assistant(Some("drop me".to_string()), None, Vec::new()),
            Message::user("U3"),
        ];
        let pinned = vec![true, true, false, true, true, false, true];
        let ranges = complete_exchange_ranges(&messages, &pinned, Some((2, 3)));
        assert_eq!(ranges, vec![(5, 6)], "only the unpinned assistant unit is droppable");
        assert!(ranges.iter().all(|&(start, end)| {
            !messages[start..end]
                .iter()
                .any(|message| matches!(message, Message::User(_)))
        }));
    }

    #[test]
    fn forced_recovery_stubs_unpinned_history_and_caps_remaining_but_keeps_pins() {
        let pinned_text = format!("PINNED{}", "p".repeat(5000));
        let stub_text = format!("STUBME{}", "s".repeat(5000));
        let newest_text = format!("NEWEST{}", "n".repeat(5000));
        let messages = vec![
            Message::system("sys"),
            Message::user("U1"),
            Message::assistant(None, None, vec![call("pinned_call")]),
            Message::tool_results(vec![result("pinned_call", &pinned_text)]),
            Message::user("U2"),
            Message::assistant(None, None, vec![call("old_call")]),
            Message::tool_results(vec![result("old_call", &stub_text)]),
            Message::user("U3"),
            Message::assistant(None, None, vec![call("new_call")]),
            Message::tool_results(vec![result("new_call", &newest_text)]),
        ];
        let pinned = vec![true, true, true, true, true, true, false, true, false, false];
        let projected = Projection { messages, pinned };
        let (projected, summary) = forced_recovery_shorten(projected);
        assert_eq!(summary.removed_results, 1);
        assert_eq!(summary.shortened_results, 1);
        assert!(summary.trimmed_bytes > 0);

        let Message::ToolResults(pinned_results) = &projected.messages[3] else {
            panic!("pinned results remain");
        };
        assert_eq!(pinned_results[0].bounded_text, pinned_text);
        let Message::ToolResults(old_results) = &projected.messages[6] else {
            panic!("old results remain");
        };
        assert_eq!(old_results[0].bounded_text, REMOVED_OUTPUT);
        let Message::ToolResults(new_results) = &projected.messages[9] else {
            panic!("new results remain");
        };
        assert!(new_results[0].bounded_text.ends_with(SHORTENED_OUTPUT));
        assert!(new_results[0].bounded_text.len() <= RECOVERY_RESULT_CAP_BYTES);
        for index in [1usize, 4, 7] {
            assert!(matches!(projected.messages[index], Message::User(_)));
            assert!(projected.pinned[index]);
        }
    }

    #[test]
    fn ordinary_trim_stub_and_drop_steps_respect_user_and_first_segment_pins() {
        let cfg = AiConfig::default();
        let pinned_text = format!("PINNED{}", "p".repeat(4 * 1024 * 1024));
        let stub_text = format!("STUBME{}", "s".repeat(4 * 1024 * 1024));
        let messages = vec![
            Message::system("sys"),
            Message::user("U1"),
            Message::assistant(None, None, vec![call("pinned_call")]),
            Message::tool_results(vec![result("pinned_call", &pinned_text)]),
            Message::user("U2"),
            Message::assistant(None, None, vec![call("old_call")]),
            Message::tool_results(vec![result("old_call", &stub_text)]),
            Message::user("U3"),
            Message::assistant(None, None, vec![call("new_call")]),
            Message::tool_results(vec![result("new_call", "small newest")]),
        ];
        let pinned = vec![true, true, true, true, true, true, false, true, false, false];
        let (projected, summary) =
            trim_to_fit(&cfg, NativeTools::default(), Projection { messages, pinned }).expect("fits after stub");
        assert_eq!(summary.removed_results, 1, "only the unpinned historical result is stubbed");
        assert_eq!(summary.dropped_exchanges, 0);
        let Message::ToolResults(pinned_results) = &projected.messages[3] else {
            panic!("pinned results remain");
        };
        assert_eq!(pinned_results[0].bounded_text, pinned_text);
        let Message::ToolResults(old_results) = &projected.messages[6] else {
            panic!("old results remain");
        };
        assert_eq!(old_results[0].bounded_text, REMOVED_OUTPUT);
        for index in [1usize, 4, 7] {
            assert!(matches!(projected.messages[index], Message::User(_)));
        }

        // Drop-step pressure: a pinned first-segment tool batch is skipped;
        // only the unpinned assistant unit is dropped, and users stay.
        let drop_pinned = format!("DROP-PIN{}", "q".repeat(4 * 1024 * 1024));
        let drop_assistant = format!("DROP-ASSISTANT{}", "a".repeat(4 * 1024 * 1024));
        let messages = vec![
            Message::system("sys"),
            Message::user("U1"),
            Message::assistant(None, None, vec![call("drop_pinned_call")]),
            Message::tool_results(vec![result("drop_pinned_call", &drop_pinned)]),
            Message::user("U2"),
            Message::assistant(Some(drop_assistant.clone()), None, Vec::new()),
            Message::user("U3"),
        ];
        let pinned = vec![true, true, true, true, true, false, true];
        let (projected, summary) =
            trim_to_fit(&cfg, NativeTools::default(), Projection { messages, pinned }).expect("fits after drop");
        assert_eq!(summary.dropped_exchanges, 1);
        assert_eq!(summary.removed_results, 0);
        let Message::ToolResults(pinned_results) = &projected.messages[3] else {
            panic!("pinned tool results survive drop pressure");
        };
        assert_eq!(pinned_results[0].bounded_text, drop_pinned);
        assert!(!projected
            .messages
            .iter()
            .any(|message| message.content().starts_with("DROP-ASSISTANT")));
        for index in [1usize, 4, 5] {
            assert!(matches!(projected.messages[index], Message::User(_)));
        }
    }
}

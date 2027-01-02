use serde::de::{Error as DeError, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::fmt;

use super::config::AiConfig;
use crate::schedule::{
    ScheduleAction, ScheduleRequest, ScheduleTrigger, MAX_COMMAND_BYTES, MAX_DELAY_SECONDS,
    MAX_PROMPT_BYTES, MAX_RUNS, MIN_DELAY_SECONDS,
};

#[path = "range_edit.rs"]
mod range_edit;
pub use range_edit::RangeEdit;
pub(crate) use range_edit::{Destination, Fingerprint, RangeOperation};
use range_edit::{EditFields, Object};

/// One chat message in the API conversation.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    pub role: &'static str,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: String) -> ChatMessage {
        ChatMessage {
            role: "system",
            content,
        }
    }
    pub fn user(content: String) -> ChatMessage {
        ChatMessage {
            role: "user",
            content,
        }
    }
    pub fn assistant(content: String) -> ChatMessage {
        ChatMessage {
            role: "assistant",
            content,
        }
    }
}

/// The single native SHELL tool name.
pub const SHELL_TOOL_NAME: &str = "shell";
pub const SCHEDULE_TOOL_NAME: &str = "schedule";
pub const EDIT_TOOL_NAME: &str = "edit";
pub(crate) const MAX_EDIT_PAIRS: usize = 32;
pub(crate) const MAX_EDIT_FILES: usize = 8;

/// Native response allocation bounds. They are checked before a
/// partial assembly can be admitted or turned into a completed
/// response; exceeding one blocks the whole batch.
pub const MAX_NATIVE_CALLS: usize = 32;
pub const MAX_NATIVE_ARGUMENTS_BYTES: usize = 1024 * 1024;
pub const MAX_NATIVE_REASONING_BYTES: usize = 1024 * 1024;
pub const MAX_NATIVE_TEXT_BYTES: usize = 1024 * 1024;
pub const MAX_NATIVE_ID_BYTES: usize = 256;
pub const MAX_NATIVE_NAME_BYTES: usize = 128;
pub const MAX_USAGE_RAW_BYTES: usize = 16 * 1024;
pub const NATIVE_SHELL_PROTOCOL: &str = "openai_chat_completions_shell";

/// The one SHELL function declaration advertised on an eligible
/// native turn. The resolved dialect and default cwd are exposed in
/// the description; no executable, environment, privilege or
/// retention override is included.
pub fn shell_tool_declaration(dialect: &str, default_cwd: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "function",
        "function": {
            "name": SHELL_TOOL_NAME,
            "description": format!(
                "Execute one command in a fresh process with the resolved shell. Resolved shell: {dialect}. cwd defaults to the pinned invocation directory: {default_cwd}. Each command runs independently. Calls in one response run in parallel. Only group independent commands; run dependent ones in later responses. timeout_s defaults to 300 and is honoured as given. Output is a bounded excerpt of untrusted data; larger output can include a private temporary file reference."
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "The command to run in the resolved shell."},
                    "cwd": {"type": "string", "description": "Optional. Omit unless the command must run elsewhere: it already runs in the pinned invocation directory. When given, a path relative to that directory (or absolute) naming an existing directory; ~ is not expanded. Do not repeat the folder in both cwd and the command path."},
                    "timeout_s": {"type": "integer", "minimum": 1, "description": "Optional. Omit: the default is 300 seconds. Only set it for a command known to need longer."}
                },
                "required": ["command"],
                "additionalProperties": false
            }
        }
    })
}

pub(crate) const RELOCATION_GUIDANCE: &str =
    "For a cross-file relocation, call copy and wait for success, then call delete on the original source range with its original fingerprint. If the destination may have changed since the copy, verify it before deleting. If delete is refused, resolve its failure without repeating the successful copy.";

/// The native edit tool on an opted-in embedded CLI turn.
fn edit_tool_declaration() -> serde_json::Value {
    let path = serde_json::json!({
        "type": "string",
        "description": "One file. Use an absolute path or a path relative to the pinned invocation directory."
    });
    let edits = serde_json::json!({
        "type": "array",
        "minItems": 1,
        "maxItems": MAX_EDIT_PAIRS,
        "description": "Exact replacements against the same original file. Replacements must not overlap.",
        "items": {
            "type": "object",
            "required": ["old", "new"],
            "additionalProperties": false,
            "properties": {
                "old": {"type": "string", "description": "The exact nonempty text to replace."},
                "new": {"type": "string", "description": "Replacement text. Use an empty string to delete old."}
            }
        }
    });
    serde_json::json!({
        "type": "function",
        "function": {
            "name": EDIT_TOOL_NAME,
            "description": format!(
                "Prefer native edit for direct file creation and modification. Use shell when edit cannot express the operation or is unsuitable. To create a file use {EDIT_CREATE_EXAMPLE}. Supply the full content as a string. The parent must exist and the destination must be absent. For exact replacements omit op or use replace. Supply either path and edits, or files with 1–{MAX_EDIT_FILES} entries. A one-entry list behaves like the single-file form and returns a per-file result. Examples: {EDIT_FORMAT_EXAMPLE} or {EDIT_FILES_EXAMPLE}\n\
                 Each old must occur exactly once in its original file; include surrounding lines to make it unique. Copy old exactly as read, including indentation; CRLF and LF are equivalent. On a miss, if a closest block is shown, check that it is the code you meant before copying old from it; otherwise reread the relevant lines. Lists validate and stage all files before publishing in order. If a later file fails, earlier writes remain. Reread and retry only the unfinished files named in the result.\n\
                 For a guarded line range, use inspect with source.path, start, end, and the exact first and last lines, excluding their endings and the file BOM. Check the preview before mutating. Read more source context if the preview is insufficient. Supply source.path, start, end and the returned fingerprint for move, copy, delete and replace_range. Supply new for replace_range. Range calls handle one operation at a time.\n\
                 For move and copy, supply destination with the exact anchor and the before line in the original destination file. Use move only within one file. Copy can use the same file or a different existing file. {RELOCATION_GUIDANCE} The fingerprint returned by copy describes the destination. Earlier shell calls and schedule submissions settle before any edit call. Later shell calls see committed changes."
            ),
            "parameters": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "op": {
                        "type": "string",
                        "enum": ["replace", "inspect", "move", "copy", "delete", "replace_range", "create"],
                        "description": "Defaults to replace. Use path and edits or files for replace. Use path and content for create."
                    },
                    "path": path,
                    "content": {
                        "type": "string",
                        "description": "Create only. Full file content as UTF-8. Use an empty string to create an empty file."
                    },
                    "edits": edits,
                    "files": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": MAX_EDIT_FILES,
                        "items": {
                            "type": "object",
                            "required": ["path", "edits"],
                            "additionalProperties": false,
                            "properties": {"path": path, "edits": edits}
                        }
                    },
                    "source": {
                        "type": "object",
                        "required": ["path", "start", "end"],
                        "additionalProperties": false,
                        "description": "The inclusive range. For inspect supply first and last. For mutations supply fingerprint as the sole proof.",
                        "properties": {
                            "path": {"type": "string", "description": "One existing file. Absolute or relative to the pinned invocation directory."},
                            "start": {"type": "integer", "minimum": 1, "description": "First line, inclusive (1-based)."},
                            "end": {"type": "integer", "minimum": 1, "description": "Last line, inclusive (1-based)."},
                            "first": {"type": "string", "description": "Inspect only. Exact text at start, excluding the ending and file BOM."},
                            "last": {"type": "string", "description": "Inspect only. Exact text at end, excluding the ending and file BOM."},
                            "fingerprint": {"type": "string", "description": "Mutations only. Copy the fingerprint verbatim from an inspect or a previous successful range edit."}
                        }
                    },
                    "destination": {
                        "type": "object",
                        "required": ["path", "before", "anchor"],
                        "additionalProperties": false,
                        "description": "Required for move and copy.",
                        "properties": {
                            "path": {"type": "string", "description": "The existing destination file. Move requires the source file. Copy also accepts a different file."},
                            "before": {"type": "integer", "minimum": 1, "description": "Insert before this original 1-based line. Use line count plus one to append."},
                            "anchor": {"type": "string", "description": "Exact full text at before, excluding its ending and file BOM. For append use the current last line, or an empty string for an empty file."}
                        }
                    },
                    "new": {"type": "string", "description": "Required for replace_range. Use an empty string to remove the range."}
                }
            }
        }
    })
}

pub fn schedule_tool_declaration() -> serde_json::Value {
    schedule_tool_declaration_for(Some("shell"))
}

fn schedule_tool_declaration_for(dialect: Option<&str>) -> serde_json::Value {
    let seconds = serde_json::json!({
        "type": "integer", "minimum": MIN_DELAY_SECONDS, "maximum": MAX_DELAY_SECONDS
    });
    let mut declaration = serde_json::json!({
        "type": "function",
        "function": {
            "name": SCHEDULE_TOOL_NAME,
            "description": concat!(
                "Use this tool for delayed execution, recurring tasks, periodic monitoring, and work that must continue after the current session or terminal closes. ",
                "Do not implement these tasks using sleep loops, background processes, or external schedulers. ",
                "Actions: notify the user. ",
                "If the requested feedback channel is unavailable, use gev notify and tell the user; do not silently substitute. ",
                "Jobs run detached in the submitting directory without a terminal."
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "delay": seconds,
                    "interval": seconds,
                    "max_runs": {"type": "integer", "minimum": 1, "maximum": MAX_RUNS},
                    "action": {"type": "string", "enum": ["tada"]}
                },
                "oneOf": [
                    {"required": ["delay"], "not": {"anyOf": [
                        {"required": ["interval"]}, {"required": ["max_runs"]}
                    ]}},
                    {"required": ["interval"], "not": {"required": ["delay"]}}
                ],
                "required": ["action"],
                "additionalProperties": false
            }
        }
    });
    if let Some(dialect) = dialect {
        let function = &mut declaration["function"];
        function["description"] = format!(concat!(
            "Use this tool for delayed execution, recurring tasks, periodic monitoring, and work that must continue after the current session or terminal closes. ",
            "Do not implement these tasks using sleep loops, background processes, or external schedulers. ",
            "For immediate work, use shell directly. ",
            "Actions: notify the user, run a {} command for deterministic work, or run an agent prompt when a later turn needs judgment. ",
            "If the requested feedback channel is unavailable, use gev notify and tell the user; do not silently substitute. ",
            "Jobs run detached in the submitting directory without a terminal. ",
            "Agent prompts must be self-contained. ",
            "Agent turns using stored provider keys require an interval with max_runs. Set max_runs to 1 to run once."
        ), dialect).into();
        let parameters = &mut function["parameters"];
        parameters["properties"]["command"] = serde_json::json!({
            "type": "string", "minLength": 1, "maxLength": MAX_COMMAND_BYTES,
            "description": "Command text, at most 8192 UTF-8 bytes."
        });
        parameters["properties"]["prompt"] = serde_json::json!({
            "type": "string", "minLength": 1, "maxLength": MAX_PROMPT_BYTES,
            "description": "Self-contained instructions for the agent turn, at most 32768 UTF-8 bytes."
        });
        parameters.as_object_mut().expect("parameters object").remove("required");
        parameters["allOf"] = serde_json::json!([{"oneOf": [
            {"required": ["action"]}, {"required": ["command"]}, {"required": ["prompt"]}
        ]}]);
    }
    declaration
}

fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    serde::Deserialize::deserialize(deserializer).map(Some)
}

/// Strict typed SHELL arguments decoded from a native call's
/// original JSON string. No coercion or repair is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellToolArguments {
    pub command: String,
    pub cwd: Option<String>,
    pub timeout_s: Option<u64>,
}

/// Decode one shell call's argument JSON once. Duplicate fields,
/// unknown fields, wrong types and a zero timeout are rejected; the
/// command and cwd strings are passed through without content checks.
/// The original string remains the replay value.
pub fn decode_shell_arguments(arguments_json: &str) -> Result<ShellToolArguments, String> {
    if let Err(e) = crate::exec::reject_duplicate_json_fields(arguments_json) {
        if e.contains("duplicate field") {
            return Err(format!("duplicate JSON field: {e}"));
        }
    }
    let value: serde_json::Value =
        serde_json::from_str(arguments_json).map_err(|e| format!("invalid JSON: {e}"))?;
    let Some(object) = value.as_object() else {
        return Err("the shell arguments must be a JSON object".to_string());
    };
    for key in object.keys() {
        if !matches!(key.as_str(), "command" | "cwd" | "timeout_s") {
            return Err(format!("unknown field '{key}'"));
        }
    }
    let command = match object.get("command") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(_) => return Err("'command' must be a string".to_string()),
        None => return Err("'command' is required".to_string()),
    };
    let cwd = match object.get("cwd") {
        None => None,
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(_) => return Err("'cwd' must be a string".to_string()),
    };
    let timeout_s = match object.get("timeout_s") {
        None => None,
        Some(value) => {
            let n = value
                .as_u64()
                .ok_or_else(|| "'timeout_s' must be a positive integer".to_string())?;
            if n == 0 {
                return Err("'timeout_s' must be greater than 0".to_string());
            }
            Some(n)
        }
    };
    Ok(ShellToolArguments {
        command,
        cwd,
        timeout_s,
    })
}

/// Provider replay data kept separate from displayed reasoning. Only
/// the concrete carriers understood by the client wire format live
/// here.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReasoningReplay {
    pub reasoning_content: Option<String>,
    pub reasoning: Option<String>,
    pub reasoning_details: Option<Vec<serde_json::Value>>,
    /// Provider-specific assistant fields that can be replayed verbatim.
    pub extras: serde_json::Map<String, serde_json::Value>,
}

/// One assembled native tool call, in provider index order.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeCall {
    pub provider_call_id: String,
    pub name: String,
    pub arguments_json: String,
    pub ordinal: usize,
    pub provider_index: usize,
    pub extras: serde_json::Map<String, serde_json::Value>,
    pub function_extras: serde_json::Map<String, serde_json::Value>,
    pub decoded_arguments: Result<NativeArguments, CallArgumentError>,
}

/// Compact valid shape included in schema refusals and the tool description.
pub(crate) const EDIT_FORMAT_EXAMPLE: &str =
    r#"{"path":"file.py","edits":[{"old":"A","new":"B"}]}"#;

const EDIT_FILES_EXAMPLE: &str = r#"{"files":[{"path":"a.txt","edits":[{"old":"A","new":"B"}]},{"path":"b.txt","edits":[{"old":"X","new":"Y"}]}]}"#;
const EDIT_CREATE_EXAMPLE: &str =
    r#"{"op":"create","path":"new.txt","content":"hello\n"}"#;
const EDIT_FILES_COUNT: &str =
    "Supply 1–8 entries in files. Add an entry or split the list into smaller requests.";

/// Exact replacements against a single existing file snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactEdit {
    pub(crate) path: String,
    pub(crate) edits: Vec<Replacement>,
}

/// Creation of one new regular file with exact UTF-8 content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateEdit {
    pub(crate) path: String,
    pub(crate) content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Replacement {
    pub(crate) old: String,
    pub(crate) new: String,
}

fn edit_schema_error(detail: &str) -> String {
    crate::edit::bounded_refusal(&format!(
        "Invalid edit arguments.\n{detail}\nCorrect format:\n{EDIT_FORMAT_EXAMPLE}\nList form:\n{EDIT_FILES_EXAMPLE}\nCreate:\n{EDIT_CREATE_EXAMPLE}"
    ))
}

fn display_key(key: &str) -> String {
    let mut shown = String::new();
    for (index, ch) in key.chars().enumerate() {
        if index == 32 {
            shown.push('…');
            break;
        }
        if ch.is_control() {
            shown.extend(ch.escape_default());
        } else {
            shown.push(ch);
        }
    }
    shown
}

fn schema_type_error<T, E: DeError>(message: &'static str) -> Result<T, E> {
    Err(E::custom(message))
}

/// A string field that rejects every other JSON type without echoing it.
struct FieldString(&'static str);

impl<'de> serde::de::DeserializeSeed<'de> for FieldString {
    type Value = String;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<String, D::Error> {
        struct StringVisitor(&'static str);
        impl<'de> Visitor<'de> for StringVisitor {
            type Value = String;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "a string for {}", self.0)
            }

            fn visit_str<E: DeError>(self, value: &str) -> Result<String, E> {
                Ok(value.to_owned())
            }

            fn visit_string<E: DeError>(self, value: String) -> Result<String, E> {
                Ok(value)
            }

            fn visit_bool<E: DeError>(self, _: bool) -> Result<String, E> {
                Err(E::custom(format!("\"{}\" expected a string", self.0)))
            }

            fn visit_i64<E: DeError>(self, _: i64) -> Result<String, E> {
                Err(E::custom(format!("\"{}\" expected a string", self.0)))
            }

            fn visit_u64<E: DeError>(self, _: u64) -> Result<String, E> {
                Err(E::custom(format!("\"{}\" expected a string", self.0)))
            }

            fn visit_f64<E: DeError>(self, _: f64) -> Result<String, E> {
                Err(E::custom(format!("\"{}\" expected a string", self.0)))
            }

            fn visit_unit<E: DeError>(self) -> Result<String, E> {
                Err(E::custom(format!("\"{}\" expected a string", self.0)))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, _: A) -> Result<String, A::Error> {
                schema_type_error("expected a string")
            }

            fn visit_map<A: MapAccess<'de>>(self, _: A) -> Result<String, A::Error> {
                schema_type_error("expected a string")
            }
        }
        deserializer.deserialize_any(StringVisitor(self.0))
    }
}

struct ItemFields {
    old: Option<String>,
    new: Option<String>,
}

impl<'de> Deserialize<'de> for ItemFields {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ItemVisitor;
        impl<'de> Visitor<'de> for ItemVisitor {
            type Value = ItemFields;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object with \"old\" and \"new\"")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ItemFields, A::Error> {
                let mut old = None;
                let mut new = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "old" => {
                            if old.is_some() {
                                return Err(A::Error::custom("duplicate field `old`"));
                            }
                            old = Some(map.next_value_seed(FieldString("old"))?);
                        }
                        "new" => {
                            if new.is_some() {
                                return Err(A::Error::custom("duplicate field `new`"));
                            }
                            new = Some(map.next_value_seed(FieldString("new"))?);
                        }
                        "oldText" | "old_string" | "newText" | "new_string" => {
                            return Err(A::Error::custom(format!(
                                "unknown field `{}`. Use \"old\" and \"new\" in each pair.",
                                display_key(&key)
                            )));
                        }
                        other => {
                            return Err(A::Error::custom(format!(
                                "unknown field `{}`, expected `old` or `new`",
                                display_key(other)
                            )));
                        }
                    }
                }
                Ok(ItemFields { old, new })
            }

            fn visit_bool<E: DeError>(self, _: bool) -> Result<ItemFields, E> {
                schema_type_error("expected an object with \"old\" and \"new\"")
            }
            fn visit_i64<E: DeError>(self, _: i64) -> Result<ItemFields, E> {
                schema_type_error("expected an object with \"old\" and \"new\"")
            }
            fn visit_u64<E: DeError>(self, _: u64) -> Result<ItemFields, E> {
                schema_type_error("expected an object with \"old\" and \"new\"")
            }
            fn visit_f64<E: DeError>(self, _: f64) -> Result<ItemFields, E> {
                schema_type_error("expected an object with \"old\" and \"new\"")
            }
            fn visit_str<E: DeError>(self, _: &str) -> Result<ItemFields, E> {
                schema_type_error("expected an object with \"old\" and \"new\"")
            }
            fn visit_string<E: DeError>(self, _: String) -> Result<ItemFields, E> {
                schema_type_error("expected an object with \"old\" and \"new\"")
            }
            fn visit_unit<E: DeError>(self) -> Result<ItemFields, E> {
                schema_type_error("expected an object with \"old\" and \"new\"")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, _: A) -> Result<ItemFields, A::Error> {
                schema_type_error("expected an object with \"old\" and \"new\"")
            }
        }
        deserializer.deserialize_any(ItemVisitor)
    }
}

struct EditList(Vec<Replacement>);

impl<'de> Deserialize<'de> for EditList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ListVisitor;
        impl<'de> Visitor<'de> for ListVisitor {
            type Value = EditList;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an array of {old, new} pairs")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<EditList, A::Error> {
                let mut pairs = Vec::new();
                let mut index = 0;
                while index < MAX_EDIT_PAIRS {
                    let Some(item) = seq.next_element::<ItemFields>()? else {
                        break;
                    };
                    let old = item.old.ok_or_else(|| {
                        A::Error::custom(format!(
                            "edits[{index}] is missing \"old\". Each array item must contain both \"old\" and \"new\"; separate {{\"old\": ...}} and {{\"new\": ...}} objects are not one replacement pair."
                        ))
                    })?;
                    let new = item.new.ok_or_else(|| {
                        A::Error::custom(format!(
                            "edits[{index}] is missing \"new\". Each array item must contain both \"old\" and \"new\"; separate {{\"old\": ...}} and {{\"new\": ...}} objects are not one replacement pair."
                        ))
                    })?;
                    pairs.push(Replacement { old, new });
                    index += 1;
                }
                if index == MAX_EDIT_PAIRS && seq.next_element::<serde::de::IgnoredAny>()?.is_some()
                {
                    return Err(A::Error::custom(
                        "\"edits\" must contain 1–32 pairs. Split larger edits into separate calls.",
                    ));
                }
                Ok(EditList(pairs))
            }

            fn visit_str<E: DeError>(self, _: &str) -> Result<EditList, E> {
                Err(E::custom("\"edits\" must be an array, not a JSON string."))
            }
            fn visit_string<E: DeError>(self, _: String) -> Result<EditList, E> {
                Err(E::custom("\"edits\" must be an array, not a JSON string."))
            }
            fn visit_map<A: MapAccess<'de>>(self, _: A) -> Result<EditList, A::Error> {
                Err(A::Error::custom(
                    "\"edits\" must be an array of {old, new} pairs, not a JSON object.",
                ))
            }
            fn visit_bool<E: DeError>(self, _: bool) -> Result<EditList, E> {
                Err(E::custom("\"edits\" must be an array of {old, new} pairs."))
            }
            fn visit_i64<E: DeError>(self, _: i64) -> Result<EditList, E> {
                Err(E::custom("\"edits\" must be an array of {old, new} pairs."))
            }
            fn visit_u64<E: DeError>(self, _: u64) -> Result<EditList, E> {
                Err(E::custom("\"edits\" must be an array of {old, new} pairs."))
            }
            fn visit_f64<E: DeError>(self, _: f64) -> Result<EditList, E> {
                Err(E::custom("\"edits\" must be an array of {old, new} pairs."))
            }
            fn visit_unit<E: DeError>(self) -> Result<EditList, E> {
                Err(E::custom("\"edits\" must be an array of {old, new} pairs."))
            }
        }
        deserializer.deserialize_any(ListVisitor)
    }
}

// serde's default scalar errors can quote the supplied argument. Report
// only the shape expected at this field.
macro_rules! reject_scalar {
    ($message:literal; $($method:ident : $ty:ty),+ $(,)?) => {
        $(
            fn $method<E: DeError>(self, _: $ty) -> Result<Self::Value, E> {
                Err(E::custom($message))
            }
        )+
    };
}

struct FileEntry(ExactEdit);

impl<'de> Deserialize<'de> for FileEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntryVisitor;
        impl<'de> Visitor<'de> for EntryVisitor {
            type Value = FileEntry;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object with path and edits")
            }

            reject_scalar!("Each files entry must be an object with path and edits.";
                visit_str: &str, visit_bool: bool, visit_i64: i64, visit_u64: u64, visit_f64: f64,
            );

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<FileEntry, A::Error> {
                let mut path = None;
                let mut edits = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "path" if path.is_none() => {
                            path = Some(map.next_value_seed(FieldString("path"))?)
                        }
                        "edits" if edits.is_none() => edits = Some(map.next_value::<EditList>()?.0),
                        "path" | "edits" => {
                            return Err(A::Error::custom(format!(
                                "Keep exactly one value for {key}."
                            )));
                        }
                        _ => {
                            return Err(A::Error::custom(format!(
                            "Remove unexpected field `{}`. Each entry takes only path and edits.",
                            display_key(&key)
                        )))
                        }
                    }
                }
                let path = path.ok_or_else(|| A::Error::custom("Add the missing path."))?;
                let edits =
                    edits.ok_or_else(|| A::Error::custom("Add the missing edits array."))?;
                if edits.is_empty() {
                    return Err(A::Error::custom("Supply 1–32 replacement pairs in edits."));
                }
                Ok(FileEntry(ExactEdit { path, edits }))
            }
        }
        deserializer.deserialize_any(EntryVisitor)
    }
}

struct FileList(Vec<ExactEdit>);

impl<'de> Deserialize<'de> for FileList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FilesVisitor;
        impl<'de> Visitor<'de> for FilesVisitor {
            type Value = FileList;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a files array of 1–8 objects with path and edits")
            }

            reject_scalar!("Use a files array of 1–8 objects with path and edits.";
                visit_str: &str, visit_bool: bool, visit_i64: i64, visit_u64: u64, visit_f64: f64,
            );

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<FileList, A::Error> {
                let mut files = Vec::new();
                for index in 1..=MAX_EDIT_FILES {
                    let entry = seq.next_element::<FileEntry>().map_err(|error| {
                        A::Error::custom(format!(
                            "files[{index}]: {error} Fix that entry and resend."
                        ))
                    })?;
                    let Some(FileEntry(edit)) = entry else { break };
                    files.push(edit);
                }
                if files.is_empty()
                    || (files.len() == MAX_EDIT_FILES
                        && seq.next_element::<serde::de::IgnoredAny>()?.is_some())
                {
                    return Err(A::Error::custom(EDIT_FILES_COUNT));
                }
                Ok(FileList(files))
            }
        }
        deserializer.deserialize_any(FilesVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditArguments {
    Exact(ExactEdit),
    Files(Vec<ExactEdit>),
    Create(CreateEdit),
    Range(RangeEdit),
}

impl<'de> Deserialize<'de> for EditArguments {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EditVisitor;
        impl<'de> Visitor<'de> for EditVisitor {
            type Value = EditArguments;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an edit arguments object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<EditArguments, A::Error> {
                let mut fields = EditFields::default();
                while let Some(key) = map.next_key::<String>()? {
                    macro_rules! read_field {
                        ($field:ident, $value:expr) => {{
                            if fields.$field.is_some() {
                                return Err(A::Error::duplicate_field(stringify!($field)));
                            }
                            fields.$field = Some($value);
                        }};
                    }
                    match key.as_str() {
                        "op" => read_field!(op, map.next_value_seed(FieldString("op"))?),
                        "path" => read_field!(path, map.next_value_seed(FieldString("path"))?),
                        "content" => read_field!(content, map.next_value_seed(FieldString("content"))?),
                        "edits" => read_field!(edits, map.next_value::<EditList>()?.0),
                        "files" => read_field!(files, map.next_value::<FileList>()?.0),
                        "source" => read_field!(source, map.next_value::<Object<_>>()?.0),
                        "destination" => read_field!(destination, map.next_value::<Object<_>>()?.0),
                        "new" => read_field!(new, map.next_value_seed(FieldString("new"))?),
                        "old" => {
                            return Err(A::Error::custom(format!(
                                "found `{key}` outside \"edits\". Wrap the pair in an \"edits\" array."
                            )));
                        }
                        other => {
                            return Err(A::Error::custom(format!(
                                "unknown edit field `{}`",
                                display_key(other)
                            )));
                        }
                    }
                }
                fields.finish()
            }

            fn visit_bool<E: DeError>(self, _: bool) -> Result<EditArguments, E> {
                schema_type_error(
                    "arguments must be an object with \"path\" and \"edits\" (expected an object)",
                )
            }
            fn visit_i64<E: DeError>(self, _: i64) -> Result<EditArguments, E> {
                schema_type_error(
                    "arguments must be an object with \"path\" and \"edits\" (expected an object)",
                )
            }
            fn visit_u64<E: DeError>(self, _: u64) -> Result<EditArguments, E> {
                schema_type_error(
                    "arguments must be an object with \"path\" and \"edits\" (expected an object)",
                )
            }
            fn visit_f64<E: DeError>(self, _: f64) -> Result<EditArguments, E> {
                schema_type_error(
                    "arguments must be an object with \"path\" and \"edits\" (expected an object)",
                )
            }
            fn visit_str<E: DeError>(self, _: &str) -> Result<EditArguments, E> {
                schema_type_error(
                    "arguments must be an object with \"path\" and \"edits\" (expected an object)",
                )
            }
            fn visit_string<E: DeError>(self, _: String) -> Result<EditArguments, E> {
                schema_type_error(
                    "arguments must be an object with \"path\" and \"edits\" (expected an object)",
                )
            }
            fn visit_unit<E: DeError>(self) -> Result<EditArguments, E> {
                schema_type_error(
                    "arguments must be an object with \"path\" and \"edits\" (expected an object)",
                )
            }
            fn visit_seq<A: SeqAccess<'de>>(self, _: A) -> Result<EditArguments, A::Error> {
                schema_type_error(
                    "arguments must be an object with \"path\" and \"edits\" (expected an object)",
                )
            }
        }
        deserializer.deserialize_any(EditVisitor)
    }
}

impl EditArguments {
    pub(crate) fn decode(arguments: &str) -> Result<Self, String> {
        let edit = serde_json::from_str::<Self>(arguments).map_err(|error| {
            let detail = error.to_string();
            let detail = if matches!(error.classify(), serde_json::error::Category::Data) {
                detail
                    .split_once(" at line ")
                    .map_or(detail.clone(), |(message, _)| message.to_owned())
            } else {
                detail
            };
            edit_schema_error(&detail)
        })?;
        if let Self::Exact(exact) = &edit {
            exact.validate_pair_count()?;
        }
        Ok(edit)
    }

    pub(crate) fn execution_label(&self) -> String {
        match self {
            Self::Exact(exact) => format!("edit {}", exact.path),
            Self::Files(files) => format!("edit ({} files)", files.len()),
            Self::Create(create) => format!("edit create {}", crate::edit::summary_path(&create.path)),
            Self::Range(range) => format!("edit {}", range.source.path),
        }
    }
}

impl ExactEdit {
    pub(crate) fn validate_pair_count(&self) -> Result<(), String> {
        if (1..=MAX_EDIT_PAIRS).contains(&self.edits.len()) {
            return Ok(());
        }
        Err(crate::edit::bounded_refusal(&format!(
            "\"edits\" must contain 1–{MAX_EDIT_PAIRS} pairs (received {}).",
            self.edits.len()
        )))
    }
}

impl<'de> Deserialize<'de> for ExactEdit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match EditArguments::deserialize(deserializer)? {
            EditArguments::Exact(exact) => Ok(exact),
            _ => Err(D::Error::custom("expected a single-file exact replacement")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeArguments {
    Shell(ShellToolArguments),
    Schedule(ScheduleRequest),
    Edit(EditArguments),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct InvocationId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Succeeded,
    Refused,
    Failed,
    Cancelled,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallArgumentError {
    InvalidArguments(String),
    UnknownTool(String),
}

impl std::fmt::Display for CallArgumentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArguments(detail) => f.write_str(detail),
            Self::UnknownTool(name) => write!(f, "unknown tool '{name}'"),
        }
    }
}

/// Decode one native call's arguments through the single live parse path.
/// The persisted call keeps the original error variant when decoding fails.
pub(crate) fn decode_native_call_arguments(
    name: &str,
    arguments_json: &str,
) -> Result<NativeArguments, CallArgumentError> {
    match name {
        SHELL_TOOL_NAME => decode_shell_arguments(arguments_json)
            .map(NativeArguments::Shell)
            .map_err(CallArgumentError::InvalidArguments),
        EDIT_TOOL_NAME => EditArguments::decode(arguments_json)
            .map(NativeArguments::Edit)
            .map_err(CallArgumentError::InvalidArguments),
        SCHEDULE_TOOL_NAME => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Arguments {
                #[serde(default, deserialize_with = "present")]
                delay: Option<u64>,
                #[serde(default, deserialize_with = "present")]
                interval: Option<u64>,
                #[serde(default, deserialize_with = "present")]
                max_runs: Option<u64>,
                #[serde(default, deserialize_with = "present")]
                action: Option<String>,
                #[serde(default, deserialize_with = "present")]
                command: Option<String>,
                #[serde(default, deserialize_with = "present")]
                prompt: Option<String>,
            }
            let args: Arguments = serde_json::from_str(arguments_json)
                .map_err(|error| CallArgumentError::InvalidArguments(error.to_string()))?;
            let invalid = |reason: &str| CallArgumentError::InvalidArguments(reason.into());
            let trigger = match (args.delay, args.interval, args.max_runs) {
                (Some(delay), None, None) => ScheduleTrigger::Once { delay },
                (None, Some(interval), max_runs) => ScheduleTrigger::Every { interval, max_runs },
                _ => return Err(invalid("specify exactly one of delay or interval, with max_runs only for interval")),
            };
            let action = match (args.action.as_deref(), args.command, args.prompt) {
                (Some("tada"), None, None) => ScheduleAction::Tada,
                (None, Some(command), None) => ScheduleAction::Command(command),
                (None, None, Some(prompt)) => ScheduleAction::Prompt(prompt),
                _ => return Err(invalid("specify exactly one of action \"tada\", command, or prompt")),
            };
            ScheduleRequest::with_trigger(trigger, action)
                .map(NativeArguments::Schedule)
                .map_err(invalid)
        }
        _ => Err(CallArgumentError::UnknownTool(name.to_owned())),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolResultError {
    InvalidArguments,
    UnknownTool,
    Custody,
    Preparation,
    Admission,
    Execution,
}

/// One terminal tool result for replay in the conversation history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    pub provider_call_id: String,
    pub invocation_id: InvocationId,
    pub status: ToolStatus,
    pub error: Option<ToolResultError>,
    pub bounded_text: String,
    /// Optional private overflow artifact/range metadata. Wire encoding sends
    /// only `bounded_text`; the metadata rides recording and history replay.
    pub artifact: Option<crate::exec::ArtifactReference>,
}

/// Structured conversation message at the client boundary. Wire JSON
/// encoding stays in this module.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    System(String),
    User(String),
    Assistant {
        text: Option<String>,
        reasoning_replay: Option<ReasoningReplay>,
        calls: Vec<NativeCall>,
    },
    ToolResults(Vec<ToolResult>),
}

impl Message {
    /// Text projection for the host's input preview and soft warning.
    pub fn as_chat_message(&self) -> Option<ChatMessage> {
        match self {
            Self::System(text) => Some(ChatMessage::system(text.clone())),
            Self::User(text) => Some(ChatMessage::user(text.clone())),
            Self::Assistant { text, calls, .. } if calls.is_empty() => {
                Some(ChatMessage::assistant(text.clone().unwrap_or_default()))
            }
            _ => None,
        }
    }

    pub fn content(&self) -> &str {
        match self {
            Self::System(text) | Self::User(text) => text,
            Self::Assistant { text, .. } => text.as_deref().unwrap_or(""),
            Self::ToolResults(_) => "",
        }
    }

    pub fn system(content: impl Into<String>) -> Message {
        Message::System(content.into())
    }
    pub fn user(content: impl Into<String>) -> Message {
        Message::User(content.into())
    }
    pub fn assistant(
        text: Option<String>,
        reasoning_replay: Option<ReasoningReplay>,
        calls: Vec<NativeCall>,
    ) -> Message {
        Message::Assistant {
            text,
            reasoning_replay,
            calls,
        }
    }
    pub fn tool_results(results: Vec<ToolResult>) -> Message {
        Message::ToolResults(results)
    }
}

/// A fully validated native response. A tool batch reaches this type
/// only when the whole response is clean; per-call argument errors
/// remain on the individual call for correlated slot handling.
#[derive(Debug, Clone, PartialEq)]
pub struct CompletedResponse {
    pub text: String,
    pub reasoning: String,
    pub reasoning_replay: Option<ReasoningReplay>,
    pub calls: Vec<NativeCall>,
    pub finish_reason: Option<String>,
    pub usage: Option<Usage>,
}

/// Provider usage facts from a completed response.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Usage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub cost: Option<f64>,
    /// The provider's usage object verbatim, as
    /// received (cache/reasoning token details and
    /// all); the research logger records and sums
    /// from this. `None` when the provider sent no
    /// usage (or in hand-built values, e.g. tests).
    pub raw: Option<serde_json::Value>,
}

impl Usage {
    pub(crate) fn from_provider(u: &serde_json::Value) -> Self {
        Self {
            prompt_tokens: u.get("prompt_tokens").and_then(|t| t.as_u64()),
            completion_tokens: u.get("completion_tokens").and_then(|t| t.as_u64()),
            cost: u.get("cost").and_then(|c| c.as_f64()),
            raw: (u.is_object()
                && serde_json::to_vec(u).is_ok_and(|bytes| bytes.len() <= MAX_USAGE_RAW_BYTES))
                .then(|| u.clone()),
        }
    }

    pub(crate) fn recording_value(&self) -> std::borrow::Cow<'_, serde_json::Value> {
        match &self.raw {
            Some(raw) => std::borrow::Cow::Borrowed(raw),
            None => std::borrow::Cow::Owned(serde_json::json!({
                "prompt_tokens": self.prompt_tokens,
                "completion_tokens": self.completion_tokens,
                "cost": self.cost,
                "raw_omitted": true,
            })),
        }
    }

    /// The muted line under an answer: `· 1,234 in /
    /// 567 out · $0.0040`, with the parts that exist.
    pub fn line(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let (Some(i), Some(o)) = (self.prompt_tokens, self.completion_tokens) {
            parts.push(format!(
                "{} in / {} out",
                group_thousands(i),
                group_thousands(o)
            ));
        } else if let Some(t) = self.prompt_tokens.or(self.completion_tokens) {
            parts.push(format!("{} tokens", group_thousands(t)));
        }
        if let Some(c) = self.cost {
            parts.push(format!("${c:.4}"));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("· {}", parts.join(" · "))
        }
    }
}

fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Events from the worker thread to the event loop.
#[derive(Debug, Clone, PartialEq)]
pub enum AiEvent {
    /// A chunk of the model's thinking.
    Reasoning(String),
    /// A chunk of the answer text.
    Token(String),
    /// The stream completed.
    Done { usage: Option<Usage> },
    /// An advertised-tool request completed with validated wire information.
    Completed(CompletedResponse),
    /// The request failed; the string is user-facing and
    /// never contains the key or the Authorization header.
    Error(String),
}

/// The exact request body a chat request sends, as a
/// JSON value: the model, the messages, and gev's
/// fixed streaming ask. One builder for the wire and
/// the research logger, so both see the same request
/// (see `request_body_bytes`).
///
/// The body never carries OpenRouter's
/// usage-accounting extension
/// (`"usage": { "include": true }`): it is not a
/// standard OpenAI property and strict providers
/// reject the whole request over the unknown
/// top-level property (Groq: HTTP 400, "property
/// 'usage' is unsupported" — Hana's repro,
/// 2026-12-08). OpenRouter returns usage and cost
/// automatically without the ask — confirmed live
/// by Jojo on Windows, 2026-12-08 — so the field
/// is dropped for every provider. The standard
/// `stream_options.include_usage` ask is unrelated
/// and goes to every provider. See the GROQ-USAGE-FIX
/// record in docs/archive/checkpoints/A8E-RECOVERY.md.
pub fn build_request_body(cfg: &AiConfig, messages: &[ChatMessage]) -> serde_json::Value {
    let msgs: Vec<serde_json::Value> = messages
        .iter()
        .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
        .collect();
    request_body_from_messages(cfg, msgs, NativeTools::default())
}

#[derive(Clone, Copy, Default)]
pub(crate) struct NativeTools<'a> {
    pub shell: Option<(&'a str, &'a str)>,
    pub schedule: bool,
    pub edit: bool,
}

fn request_body_from_messages(
    cfg: &AiConfig,
    msgs: Vec<serde_json::Value>,
    advertised: NativeTools<'_>,
) -> serde_json::Value {
    let mut body = serde_json::json!({
        "model": cfg.model,
        "messages": msgs,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if let Some(temperature) = cfg.temperature {
        body["temperature"] = serde_json::json!(temperature);
    }
    let mut tools = Vec::new();
    if let Some((dialect, default_cwd)) = advertised.shell {
        tools.push(shell_tool_declaration(dialect, default_cwd));
    }
    if advertised.schedule {
        let dialect = advertised.shell.map(|(dialect, _)| dialect)
            .filter(|dialect| *dialect != "unavailable");
        tools.push(schedule_tool_declaration_for(dialect));
    }
    if advertised.edit {
        tools.push(edit_tool_declaration());
    }
    if !tools.is_empty() {
        body["tools"] = tools.into();
    }
    body
}

/// Verified provider replay exclusions. Groq's gpt-oss stream carries a
/// response-only `channel` field, and Groq rejects `channel` on an assistant
/// message during replay (live fixture, 2026-12-25).
fn replay_excluded(cfg: &AiConfig, field: &str) -> bool {
    field == "channel" && cfg.host().eq_ignore_ascii_case("api.groq.com")
}

/// Request body for the structured native message boundary. With
/// `shell` present it carries the one SHELL function declaration;
/// with `None` it is the unchanged tool-free request shape.
pub fn build_native_request_body(
    cfg: &AiConfig,
    messages: &[Message],
    shell: Option<(&str, &str)>,
) -> serde_json::Value {
    build_request_with_tools(
        cfg,
        messages,
        NativeTools {
            shell,
            ..NativeTools::default()
        },
    )
}

pub(crate) fn build_request_with_tools(
    cfg: &AiConfig,
    messages: &[Message],
    advertised: NativeTools<'_>,
) -> serde_json::Value {
    let mut msgs = Vec::new();
    for message in messages {
        match message {
            Message::System(content) => {
                msgs.push(serde_json::json!({ "role": "system", "content": content }));
            }
            Message::User(content) => {
                msgs.push(serde_json::json!({ "role": "user", "content": content }));
            }
            Message::Assistant {
                text,
                reasoning_replay,
                calls,
            } => {
                let mut assistant = reasoning_replay
                    .as_ref()
                    .map(|replay| replay.extras.clone())
                    .unwrap_or_default();
                assistant.retain(|key, _| !replay_excluded(cfg, key));
                assistant.insert("role".to_string(), serde_json::json!("assistant"));
                assistant.insert(
                    "content".to_string(),
                    serde_json::json!(text.as_deref().unwrap_or("")),
                );
                if let Some(replay) = reasoning_replay {
                    if let Some(reasoning_content) = &replay.reasoning_content {
                        assistant.insert(
                            "reasoning_content".to_string(),
                            serde_json::json!(reasoning_content),
                        );
                    }
                    if let Some(reasoning) = &replay.reasoning {
                        assistant.insert("reasoning".to_string(), serde_json::json!(reasoning));
                    }
                    if let Some(reasoning_details) = &replay.reasoning_details {
                        assistant.insert(
                            "reasoning_details".to_string(),
                            serde_json::json!(reasoning_details),
                        );
                    }
                }
                if !calls.is_empty() {
                    let mut ordered: Vec<_> = calls.iter().collect();
                    ordered.sort_by_key(|call| call.ordinal);
                    let tool_calls: Vec<_> = ordered.into_iter().map(|call| {
                        let mut function = call.function_extras.clone();
                        function.insert("name".into(), serde_json::json!(call.name));
                        function.insert("arguments".into(), serde_json::json!(call.arguments_json));
                        let mut item = call.extras.clone();
                        item.insert("id".into(), serde_json::json!(call.provider_call_id));
                        item.insert("type".into(), serde_json::json!("function"));
                        item.insert("function".into(), function.into());
                        serde_json::Value::Object(item)
                    }).collect();
                    assistant.insert("tool_calls".to_string(), serde_json::json!(tool_calls));
                }
                msgs.push(serde_json::Value::Object(assistant));
            }
            Message::ToolResults(results) => {
                for result in results {
                    msgs.push(serde_json::json!({
                        "role": "tool",
                        "tool_call_id": result.provider_call_id,
                        "content": result.bounded_text,
                    }));
                }
            }
        }
    }
    request_body_from_messages(cfg, msgs, advertised)
}

/// The request body's exact bytes. The client sends
/// these very bytes (never a re-serialisation), so a
/// recorded copy is byte-identical to the wire.
pub fn request_body_bytes(cfg: &AiConfig, messages: &[ChatMessage]) -> Vec<u8> {
    serde_json::to_vec(&build_request_body(cfg, messages)).unwrap_or_default()
}

/// Exact bytes for a structured native request body.
pub fn native_request_body_bytes(
    cfg: &AiConfig,
    messages: &[Message],
    shell: Option<(&str, &str)>,
) -> Vec<u8> {
    serde_json::to_vec(&build_native_request_body(cfg, messages, shell)).unwrap_or_default()
}

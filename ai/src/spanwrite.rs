//! The `ai.toml` span writer (A6f-3): span-scoped
//! edits and removals of individual
//! `[[providers]]` entries, and of the top-level
//! `provider = "..."` selector line, in the
//! engine's configuration file. This is the
//! production form of the A6f-1 assessment probe
//! (whose corpus tests remain in `client` as
//! that stage's record), adopted under the
//! ratified A6f-1 decisions (OD-2/OD-6) with one
//! amendment from Jojo's A6f-2 safeguards, noted
//! at the comment-attachment rule below.
//!
//! The writer is a pure text→text function set:
//! it performs no I/O and holds no lock. The
//! management layer (`crate::manage`) runs it
//! inside the persistence mechanism's verified
//! transaction, so the text it judges is the
//! file's fresh bytes under the file's lock, and
//! a verdict of [`SpanVerdict::Applied`] is the
//! exact text the transaction commits.
//!
//! How a span earns trust (the probe's design,
//! unchanged): semantics come from the REAL
//! parser — a mirror of
//! `AiProviders::from_toml_str`'s entry
//! filtering over the `toml::Value` view,
//! self-checked against the parser's actual
//! output on every call, a disagreement being a
//! refusal — while byte spans come from a
//! string-aware line scan that must agree with
//! the parser on the entry count before any span
//! is believed. Every `Applied` verdict is
//! round-trip-verified: the produced text must
//! parse to exactly the intended effective set,
//! modeled on the document (so the dedup side
//! effects of the write itself — a removal
//! promoting a shadowed duplicate, a rename
//! shadowing a later entry — are accounted for,
//! not assumed away). What cannot be proven is
//! [`SpanVerdict::Unmanaged`], with the reason:
//! whole-file (unparseable, `providers` not an
//! array of tables, scan/parser count
//! disagreement — which is how the inline array
//! form refuses) or per-entry (the target is
//! the synthesized flat/default provider, which
//! has no span; or a known field the parser
//! reads is not locatable as exactly one
//! bare-key field line — quoted or dotted keys).
//!
//! The write discipline inside a span is the
//! append block's own (`provider_block`): the
//! four original fields always carry lines; an
//! `auth` line only where derivation from
//! `api_key_env` would lose the method (the
//! **auth companion rule**: an `api_key_env`
//! edit that would flip the derived method
//! writes the current method explicitly); a
//! `credential` line only when a reference is
//! named. Replaced lines keep their own indent
//! and terminator; CRLF files stay CRLF; a
//! missing final newline stays missing. Bytes
//! outside the target span are preserved
//! exactly — unknown fields, foreign tables,
//! and formatting included.
//!
//! Targeting is by **first effective entry**:
//! the first entry under the name in the
//! parser's effective list, mapped back to its
//! raw span — never the first raw match (a raw
//! entry the parser skips is not edited).
//! Already-applied detection compares PARSED
//! state, never bytes, so a retry after an
//! uncertain commit resolves truthfully and a
//! removal retry never removes a promoted
//! duplicate in the original's place.
//!
//! **Comment attachment, as amended.** A comment
//! block directly above an entry's header goes
//! with the entry when the block is *detached
//! from what precedes it* — the line above the
//! block is blank, is a table header, or does
//! not exist. When the block instead abuts
//! content above it (a field line of a preceding
//! entry or foreign table, or other content),
//! its attachment is ambiguous — it may be that
//! content's trailing note rather than this
//! entry's doc block — and the removal span
//! starts at the header: **the comments are
//! preserved** (Jojo's A6f-2 safeguard 4,
//! amending the A6f-1 probe's mechanical rule,
//! whose pinned edge cell remains in `client`
//! as the record of the trade that was
//! reconsidered). A blank line between a comment
//! block and the header detaches the block
//! entirely, as before: it survives.

use super::client::{interpret_auth, AiConfig, AiProviders, AuthMethod, Provider};

/// The verdict of a span edit or removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpanVerdict {
    /// The write is proven: this is the file's
    /// new full text.
    Applied(String),
    /// The intended post-state already holds, by
    /// parsed-state comparison: nothing to
    /// write.
    AlreadyApplied,
    /// The span (or the file) is not provable:
    /// nothing may be written. The reason names
    /// what could not be proven.
    Unmanaged(String),
}

/// The TOML lexer state at a point in the file
/// (the line scanner's states).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LexState {
    Normal,
    Basic,
    Literal,
    MultiBasic,
    MultiLiteral,
    Comment,
}

/// One physical line with its lexer facts.
#[derive(Debug, Clone)]
struct Line {
    start: usize,
    end: usize,
    term_len: usize,
    start_state: LexState,
    end_state: LexState,
    start_depth: i32,
}

fn line_text<'a>(text: &'a str, line: &Line) -> &'a str {
    &text[line.start..line.end - line.term_len]
}

/// Split `text` into lines, tracking the TOML
/// lexer state at each line's start and end
/// (basic/literal strings, their multi-line
/// forms, comments) and the Normal-state bracket
/// depth, so a header-shaped line inside a
/// string or an array value is never mistaken
/// for a table header.
fn scan_lines(text: &str) -> Vec<Line> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut state = LexState::Normal;
    let mut depth: i32 = 0;
    let mut i = 0usize;
    let mut line_start = 0usize;
    let mut line_start_state = LexState::Normal;
    let mut line_start_depth = 0i32;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            let term_len = if i > line_start && bytes[i - 1] == b'\r' {
                2
            } else {
                1
            };
            lines.push(Line {
                start: line_start,
                end: i + 1,
                term_len,
                start_state: line_start_state,
                end_state: state,
                start_depth: line_start_depth,
            });
            i += 1;
            line_start = i;
            if matches!(state, LexState::Comment | LexState::Basic | LexState::Literal) {
                state = LexState::Normal;
            }
            line_start_state = state;
            line_start_depth = depth;
            continue;
        }
        match state {
            LexState::Normal => match b {
                b'#' => state = LexState::Comment,
                b'"' => {
                    if bytes[i..].starts_with(b"\"\"\"") {
                        state = LexState::MultiBasic;
                        i += 2;
                    } else {
                        state = LexState::Basic;
                    }
                }
                b'\'' => {
                    if bytes[i..].starts_with(b"'''") {
                        state = LexState::MultiLiteral;
                        i += 2;
                    } else {
                        state = LexState::Literal;
                    }
                }
                b'[' => depth += 1,
                b']' => depth -= 1,
                _ => {}
            },
            LexState::Basic => {
                if b == b'\\' && i + 1 < bytes.len() && bytes[i + 1] != b'\n' {
                    i += 1;
                } else if b == b'"' {
                    state = LexState::Normal;
                }
            }
            LexState::Literal => {
                if b == b'\'' {
                    state = LexState::Normal;
                }
            }
            LexState::MultiBasic => {
                if b == b'\\' && i + 1 < bytes.len() && bytes[i + 1] != b'\n' {
                    i += 1;
                } else if bytes[i..].starts_with(b"\"\"\"") {
                    state = LexState::Normal;
                    i += 2;
                }
            }
            LexState::MultiLiteral => {
                if bytes[i..].starts_with(b"'''") {
                    state = LexState::Normal;
                    i += 2;
                }
            }
            LexState::Comment => {}
        }
        i += 1;
    }
    if line_start < bytes.len() {
        lines.push(Line {
            start: line_start,
            end: bytes.len(),
            term_len: 0,
            start_state: line_start_state,
            end_state: state,
            start_depth: line_start_depth,
        });
    }
    lines
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Header {
    Providers,
    Other,
}

/// Classify a line (already known to start in
/// Normal state at bracket depth 0) as a table
/// header. Only the exact `[[providers]]`
/// spelling — the one the append gate admits —
/// is a providers header; anything else
/// header-shaped is Other (it ends an entry
/// region, and if the parser counts an entry
/// the scan missed, the agreement check refuses
/// the file).
fn header_of(content: &str) -> Option<Header> {
    let t = content.trim_start();
    if !t.starts_with('[') {
        return None;
    }
    if let Some(rest) = t.strip_prefix("[[providers]]") {
        let rest = rest.trim_start();
        if rest.is_empty() || rest.starts_with('#') {
            return Some(Header::Providers);
        }
    }
    Some(Header::Other)
}

/// The bare key of a `key = value` line, when
/// the line has that shape with a bare key.
/// Quoted and dotted keys return None — the
/// scan cannot classify them, which the
/// per-entry safety check turns into an
/// Unmanaged verdict for the affected entry.
fn field_key(content: &str) -> Option<String> {
    let t = content.trim_start();
    let mut end = 0usize;
    for (i, c) in t.char_indices() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            if i == 0 && c.is_ascii_digit() {
                return None;
            }
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    let rest = t[end..].trim_start();
    if rest.starts_with('=') && !rest.starts_with("==") {
        Some(t[..end].to_string())
    } else {
        None
    }
}

#[derive(Debug, Clone)]
struct Field {
    key: String,
    line: usize,
    value_last_line: usize,
}

#[derive(Debug, Clone)]
struct Entry {
    header_line: usize,
    /// First line of the remove span: the
    /// attached comment block's first line, or
    /// the header line when no block attaches
    /// (no block, a blank-detached block, or an
    /// ambiguously attached block — preserved,
    /// per the module doc's amended rule).
    attach_line: usize,
    /// The entry's last field line — the end of
    /// its content. Comments and blank lines
    /// after the last field line are NOT part of
    /// the entry (they are the file's trailing
    /// matter in that region).
    last_field_line: usize,
    fields: Vec<Field>,
    /// Why this entry's span is not provable,
    /// when it is not.
    unsafe_reason: Option<String>,
}

impl Entry {
    fn field(&self, key: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.key == key)
    }
}

const KNOWN_KEYS: [&str; 6] = [
    "name",
    "base_url",
    "api_key_env",
    "auth",
    "credential",
    "model",
];

/// Scan `text` for provider entry spans and
/// validate them against the parsed document.
/// Returns the entries (in document order,
/// index-aligned with the parser's raw
/// `providers` array) or an Unmanaged reason for
/// the whole file.
fn scan(text: &str) -> Result<Vec<Entry>, String> {
    let value: toml::Value =
        toml::from_str(text).map_err(|_| "the file does not parse as TOML".to_string())?;
    let empty: &[toml::Value] = &[];
    let raw_entries: &[toml::Value] = match value.get("providers") {
        None => empty,
        Some(toml::Value::Array(items)) => items,
        Some(_) => return Err("the providers key is not an array of tables".to_string()),
    };
    if raw_entries.iter().any(|e| !e.is_table()) {
        return Err("a providers element is not a table".to_string());
    }
    let lines = scan_lines(text);
    let mut entries: Vec<Entry> = Vec::new();
    let mut current: Option<Entry> = None;
    for (idx, line) in lines.iter().enumerate() {
        let content = line_text(text, line);
        if line.start_state == LexState::Normal && line.start_depth == 0 {
            if let Some(header) = header_of(content) {
                if let Some(entry) = current.take() {
                    entries.push(entry);
                }
                if header == Header::Providers {
                    // The comment block directly
                    // above the header (comment-only
                    // lines, no blank between).
                    let mut attach = idx;
                    while attach > 0 {
                        let above = &lines[attach - 1];
                        let above_text = line_text(text, above);
                        if above.start_state == LexState::Normal
                            && above_text.trim_start().starts_with('#')
                        {
                            attach -= 1;
                        } else {
                            break;
                        }
                    }
                    // The amended attachment rule
                    // (module doc): the block goes
                    // with the entry only when it is
                    // detached from what precedes
                    // it — the line above the block
                    // is blank, a header, or absent.
                    // Abutting content makes the
                    // attachment ambiguous, and the
                    // block is preserved.
                    if attach < idx && attach > 0 {
                        let above = &lines[attach - 1];
                        let above_text = line_text(text, above);
                        let detached = above.start_state == LexState::Normal
                            && (above_text.trim().is_empty()
                                || header_of(above_text).is_some());
                        if !detached {
                            attach = idx;
                        }
                    }
                    current = Some(Entry {
                        header_line: idx,
                        attach_line: attach,
                        last_field_line: idx,
                        fields: Vec::new(),
                        unsafe_reason: None,
                    });
                }
                continue;
            }
        }
        if let Some(entry) = current.as_mut() {
            if line.start_state == LexState::Normal && line.start_depth == 0 {
                if let Some(key) = field_key(content) {
                    // The value ends on the first
                    // line at or after this one
                    // whose end state is a
                    // line-scoped one (a scalar ends
                    // here; a multi-line string ends
                    // where it closes).
                    let mut last = idx;
                    while last < lines.len()
                        && !matches!(lines[last].end_state, LexState::Normal | LexState::Comment)
                    {
                        last += 1;
                    }
                    if last >= lines.len() {
                        return Err(
                            "a field value does not terminate within the file".to_string()
                        );
                    }
                    entry.fields.push(Field {
                        key,
                        line: idx,
                        value_last_line: last,
                    });
                    entry.last_field_line = last;
                }
            }
        }
    }
    if let Some(entry) = current.take() {
        entries.push(entry);
    }
    if entries.len() != raw_entries.len() {
        return Err(format!(
            "the scan finds {} entry spans but the parser counts {} entries — span safety cannot be proven",
            entries.len(),
            raw_entries.len()
        ));
    }
    // Per-entry safety: every known key the
    // parser sees (as a string) must have exactly
    // one field line in the span, or the writer
    // cannot prove it would edit the line the
    // parser reads.
    for (entry, raw) in entries.iter_mut().zip(raw_entries.iter()) {
        for key in KNOWN_KEYS {
            let parser_sees = raw.get(key).is_some_and(|v| v.is_str());
            let found = entry.fields.iter().filter(|f| f.key == key).count();
            if parser_sees && found != 1 {
                entry.unsafe_reason = Some(format!(
                    "the parser sees a `{key}` the scan cannot locate as exactly one field line (quoted or dotted key?)"
                ));
            }
            if !parser_sees && found > 0 {
                entry.unsafe_reason = Some(format!(
                    "the scan sees a `{key}` line the parser does not read as a string"
                ));
            }
        }
    }
    Ok(entries)
}

/// The effective provider list with, for each
/// entry, the raw `[[providers]]` index it came
/// from (`usize::MAX` for the synthesized flat
/// provider and the built-in default). A mirror
/// of `AiProviders::from_toml_str`'s filtering
/// (trim, skip unusable, first-wins on exact
/// names, `interpret_auth`), SELF-CHECKED
/// against the real parser's output: any
/// disagreement is an error, so a mirror bug
/// degrades to a refusal, never to a wrong span.
fn effective(text: &str) -> Result<(Vec<Provider>, Vec<usize>), String> {
    let value: toml::Value =
        toml::from_str(text).map_err(|_| "the file does not parse as TOML".to_string())?;
    let parsed = AiProviders::from_toml_str(text);
    let (list, raw_idx) = mirror(&value);
    if list != parsed.list {
        return Err(
            "the writer's mirror of the parser disagrees with the parser — refusing".to_string(),
        );
    }
    Ok((list, raw_idx))
}

/// The mirror itself, over an already-parsed
/// document — also used to MODEL a post-write
/// state (the document with one raw entry
/// replaced or removed), which is how the
/// writer knows the intended effective set even
/// when a write changes the dedup landscape
/// (removing the effective entry of a duplicated
/// name promotes the shadowed one; a rename can
/// shadow a later entry).
fn mirror(value: &toml::Value) -> (Vec<Provider>, Vec<usize>) {
    let raw_str = |t: &toml::Value, k: &str| -> Option<String> {
        t.get(k).and_then(|v| v.as_str()).map(str::to_string)
    };
    let trimmed = |t: &toml::Value, k: &str| -> String {
        raw_str(t, k)
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let mut list: Vec<Provider> = Vec::new();
    let mut raw_idx: Vec<usize> = Vec::new();
    // The v1 flat synthesis, mirrored (the root
    // Value IS the top-level table).
    let flat_present = value.get("base_url").is_some()
        || value.get("model").is_some()
        || value.get("api_key_env").is_some();
    if flat_present {
        let t = &value;
        let mut flat = AiConfig::default();
        if let Some(v) = raw_str(t, "base_url").filter(|s| !s.trim().is_empty()) {
            flat.base_url = v.trim().trim_end_matches('/').to_string();
        }
        if let Some(v) = raw_str(t, "model").filter(|s| !s.trim().is_empty()) {
            flat.model = v.trim().to_string();
        }
        if let Some(v) = raw_str(t, "api_key_env") {
            flat.api_key_env = v.trim().to_string();
        }
        let name = if flat.base_url.contains("openrouter.ai") {
            "OpenRouter"
        } else {
            "default"
        };
        if let Ok((auth, credential)) = interpret_auth(
            raw_str(t, "auth").as_deref(),
            &flat.api_key_env,
            raw_str(t, "credential").as_deref(),
        ) {
            list.push(Provider {
                name: name.to_string(),
                base_url: flat.base_url,
                model: flat.model,
                api_key_env: flat.api_key_env,
                auth,
                credential,
            });
            raw_idx.push(usize::MAX);
        }
    }
    let empty: &[toml::Value] = &[];
    let raw_entries: &[toml::Value] = match value.get("providers") {
        Some(toml::Value::Array(items)) => items,
        _ => empty,
    };
    for (i, entry) in raw_entries.iter().enumerate() {
        let name = trimmed(entry, "name");
        let base_url_raw = trimmed(entry, "base_url");
        if name.is_empty() || base_url_raw.is_empty() {
            continue;
        }
        if list.iter().any(|p| p.name == name) {
            continue;
        }
        let api_key_env = trimmed(entry, "api_key_env");
        let Ok((auth, credential)) = interpret_auth(
            raw_str(entry, "auth").as_deref(),
            &api_key_env,
            raw_str(entry, "credential").as_deref(),
        ) else {
            continue;
        };
        list.push(Provider {
            name,
            base_url: base_url_raw.trim_end_matches('/').to_string(),
            model: trimmed(entry, "model"),
            api_key_env,
            auth,
            credential,
        });
        raw_idx.push(i);
    }
    if list.is_empty() {
        list.push(Provider::default_openrouter());
        raw_idx.push(usize::MAX);
    }
    (list, raw_idx)
}

/// The effective set the parser would compute if
/// raw entry `raw` carried exactly `target`'s
/// definition (modeled on the document, not on
/// the effective list, so dedup side effects are
/// modeled too). The modeled entry states its
/// auth explicitly, which `interpret_auth` reads
/// back as the target's method in every case the
/// writer can produce.
fn modeled_after_edit(text: &str, raw: usize, target: &Provider) -> Vec<Provider> {
    let mut value: toml::Value = toml::from_str(text).unwrap();
    let mut table = toml::map::Map::new();
    table.insert("name".into(), toml::Value::String(target.name.clone()));
    table.insert(
        "base_url".into(),
        toml::Value::String(target.base_url.clone()),
    );
    table.insert(
        "api_key_env".into(),
        toml::Value::String(target.api_key_env.clone()),
    );
    table.insert("model".into(), toml::Value::String(target.model.clone()));
    table.insert(
        "auth".into(),
        toml::Value::String(target.auth.as_str().to_string()),
    );
    if !target.credential.is_empty() {
        table.insert(
            "credential".into(),
            toml::Value::String(target.credential.clone()),
        );
    }
    if let Some(toml::Value::Array(items)) = value.get_mut("providers") {
        if raw < items.len() {
            items[raw] = toml::Value::Table(table);
        }
    }
    mirror(&value).0
}

/// The effective set the parser would compute
/// with raw entry `raw` deleted from the
/// document (promotions of shadowed duplicates
/// included).
fn modeled_after_remove(text: &str, raw: usize) -> Vec<Provider> {
    let mut value: toml::Value = toml::from_str(text).unwrap();
    if let Some(toml::Value::Array(items)) = value.get_mut("providers") {
        if raw < items.len() {
            items.remove(raw);
        }
    }
    mirror(&value).0
}

/// The line a field of the target entry should
/// carry, in the append block's own discipline
/// (`provider_block`): the four original fields
/// always; an `auth` line only where the
/// derivation from `api_key_env` would lose the
/// method; a `credential` line whenever a
/// reference is named.
fn desired_line(target: &Provider, key: &str) -> Option<String> {
    let value: Option<&str> = match key {
        "name" => Some(target.name.as_str()),
        "base_url" => Some(target.base_url.as_str()),
        "api_key_env" => Some(target.api_key_env.as_str()),
        "model" => Some(target.model.as_str()),
        "auth" => {
            if target.auth != AuthMethod::derive(&target.api_key_env) {
                Some(target.auth.as_str())
            } else {
                None
            }
        }
        "credential" => {
            if target.credential.is_empty() {
                None
            } else {
                Some(&target.credential)
            }
        }
        _ => None,
    };
    value.map(|v| format!("{key} = {}", super::client::toml_basic_string(v)))
}

fn field_value(p: &Provider, key: &str) -> String {
    match key {
        "name" => p.name.clone(),
        "base_url" => p.base_url.clone(),
        "api_key_env" => p.api_key_env.clone(),
        "model" => p.model.clone(),
        "auth" => p.auth.as_str().to_string(),
        "credential" => p.credential.clone(),
        _ => String::new(),
    }
}

/// Reassemble `text` with per-line
/// replacements/deletions and insert-after lines
/// applied. Line indices refer to `lines` (from
/// [`scan_lines`] on the same text); bytes
/// outside the touched lines are copied
/// verbatim.
fn reassemble(
    text: &str,
    lines: &[Line],
    replace: &std::collections::BTreeMap<usize, Option<String>>,
    insert_after: &std::collections::BTreeMap<usize, Vec<String>>,
) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, line) in lines.iter().enumerate() {
        match replace.get(&idx) {
            Some(Some(new_content)) => {
                out.push_str(new_content);
                out.push_str(&text[line.end - line.term_len..line.end]);
            }
            Some(None) => {}
            None => out.push_str(&text[line.start..line.end]),
        }
        if let Some(extra) = insert_after.get(&idx) {
            for extra_line in extra {
                out.push_str(extra_line);
            }
        }
    }
    out
}

fn line_terminator(text: &str, lines: &[Line], idx: usize) -> String {
    let line = &lines[idx];
    text[line.end - line.term_len..line.end].to_string()
}

fn indent_of(text: &str, lines: &[Line], idx: usize) -> String {
    let content = line_text(text, &lines[idx]);
    let trimmed = content.trim_start();
    content[..content.len() - trimmed.len()].to_string()
}

/// Edit the first EFFECTIVE provider named
/// `name` so it parses to `target`, changing
/// only lines inside that entry's span.
/// `target` is in the parser's normalized form
/// (as the management layer holds it: trimmed,
/// endpoint without trailing slashes).
pub fn span_edit(text: &str, name: &str, target: &Provider) -> SpanVerdict {
    let entries = match scan(text) {
        Ok(e) => e,
        Err(reason) => return SpanVerdict::Unmanaged(reason),
    };
    let (list, raw_idx) = match effective(text) {
        Ok(pair) => pair,
        Err(reason) => return SpanVerdict::Unmanaged(reason),
    };
    let Some(pos) = list.iter().position(|p| p.name == name) else {
        // A rename that already landed leaves the
        // target itself in the list.
        if target.name != name && list.iter().any(|p| p == target) {
            return SpanVerdict::AlreadyApplied;
        }
        return SpanVerdict::Unmanaged(format!(
            "no effective provider named {name} to edit"
        ));
    };
    let current = &list[pos];
    if current == target {
        return SpanVerdict::AlreadyApplied;
    }
    if target.name.trim().is_empty() || target.base_url.trim().is_empty() {
        return SpanVerdict::Unmanaged(
            "invalid target: a provider needs a name and a base URL".to_string(),
        );
    }
    if target.auth == AuthMethod::Stored && target.credential.is_empty() {
        return SpanVerdict::Unmanaged(
            "invalid target: auth = \"stored\" requires a credential reference".to_string(),
        );
    }
    let raw = raw_idx[pos];
    if raw == usize::MAX {
        return SpanVerdict::Unmanaged(
            "the target is the synthesized flat/default provider — it has no [[providers]] span"
                .to_string(),
        );
    }
    let entry = &entries[raw];
    if let Some(reason) = &entry.unsafe_reason {
        return SpanVerdict::Unmanaged(reason.clone());
    }
    let lines = scan_lines(text);
    // The fields the edit names: those whose
    // target value differs from the current
    // parsed value.
    let named: Vec<&str> = KNOWN_KEYS
        .iter()
        .copied()
        .filter(|k| field_value(current, k) != field_value(target, k))
        .collect();
    let mut replace: std::collections::BTreeMap<usize, Option<String>> =
        std::collections::BTreeMap::new();
    let mut insert_after: std::collections::BTreeMap<usize, Vec<String>> =
        std::collections::BTreeMap::new();
    // Insertion anchor: the last field line at or
    // before the missing field's canonical
    // position, else the header line.
    let entry_indent = entry
        .fields
        .first()
        .map(|f| indent_of(text, &lines, f.line))
        .unwrap_or_default();
    let file_term = lines
        .iter()
        .position(|l| l.term_len > 0)
        .map(|i| line_terminator(text, &lines, i))
        .unwrap_or_else(|| "\n".to_string());
    let anchor_for = |key: &str, fields: &[Field]| -> usize {
        let order = KNOWN_KEYS.iter().position(|k| *k == key).unwrap();
        let mut anchor = None;
        for f in fields {
            let fo = KNOWN_KEYS
                .iter()
                .position(|k| *k == f.key)
                .unwrap_or(usize::MAX);
            if fo < order {
                anchor = Some(f.value_last_line);
            }
        }
        anchor.unwrap_or(entry.header_line)
    };
    for key in KNOWN_KEYS {
        let is_named = named.contains(&key);
        if key == "auth" && !is_named {
            // Companion rule: an api_key_env change
            // must not silently change the
            // effective method. An explicit auth
            // line already pins it; with no line,
            // the derivation rules — so if the new
            // env derives a different method than
            // the current one, the current method
            // is written explicitly.
            if named.contains(&"api_key_env")
                && entry.field("auth").is_none()
                && AuthMethod::derive(&target.api_key_env) != current.auth
            {
                let anchor = anchor_for("auth", &entry.fields);
                let term = if anchor == entry.header_line {
                    file_term.clone()
                } else {
                    line_terminator(text, &lines, anchor)
                };
                insert_after.entry(anchor).or_default().push(format!(
                    "{}auth = {}{term}",
                    entry_indent,
                    super::client::toml_basic_string(current.auth.as_str())
                ));
            }
            continue;
        }
        if !is_named {
            continue;
        }
        match (desired_line(target, key), entry.field(key)) {
            (Some(_), Some(field)) => {
                let indent = indent_of(text, &lines, field.line);
                // Replace the field's whole line
                // range (a multi-line value takes
                // its lines with it).
                let desired = desired_line(target, key).unwrap();
                replace.insert(field.line, Some(format!("{indent}{desired}")));
                for extra in (field.line + 1)..=field.value_last_line {
                    replace.insert(extra, None);
                }
            }
            (Some(desired), None) => {
                let anchor = anchor_for(key, &entry.fields);
                let term = if anchor == entry.header_line {
                    file_term.clone()
                } else {
                    line_terminator(text, &lines, anchor)
                };
                insert_after
                    .entry(anchor)
                    .or_default()
                    .push(format!("{entry_indent}{desired}{term}"));
            }
            (None, Some(field)) => {
                for doomed in field.line..=field.value_last_line {
                    replace.insert(doomed, None);
                }
            }
            (None, None) => {}
        }
    }
    let out = reassemble(text, &lines, &replace, &insert_after);
    // The writer never returns an unverified
    // write: the output must parse to exactly the
    // intended effective set (modeled on the
    // document, so dedup side effects of the edit
    // itself are accounted for).
    let intended = modeled_after_edit(text, raw, target);
    match effective(&out) {
        Ok((after, _)) if after == intended => SpanVerdict::Applied(out),
        Ok(_) => SpanVerdict::Unmanaged(
            "the post-write parse does not match the intended effective set".to_string(),
        ),
        Err(reason) => SpanVerdict::Unmanaged(format!(
            "the post-write parse cannot be verified: {reason}"
        )),
    }
}

/// Remove the span of the entry carrying
/// `expected` (the full six-field definition, as
/// the management layer holds it from the
/// effective list). Already-applied detection
/// compares PARSED state: when no effective
/// entry equals `expected`, the removal's
/// intended end state already holds — including
/// the case where a shadowed duplicate has
/// surfaced in its place, which a retry must NOT
/// remove.
pub fn span_remove(text: &str, expected: &Provider) -> SpanVerdict {
    let entries = match scan(text) {
        Ok(e) => e,
        Err(reason) => return SpanVerdict::Unmanaged(reason),
    };
    let (list, raw_idx) = match effective(text) {
        Ok(pair) => pair,
        Err(reason) => return SpanVerdict::Unmanaged(reason),
    };
    let Some(pos) = list.iter().position(|p| p == expected) else {
        return SpanVerdict::AlreadyApplied;
    };
    let raw = raw_idx[pos];
    if raw == usize::MAX {
        return SpanVerdict::Unmanaged(
            "the target is the synthesized flat/default provider — it has no [[providers]] span"
                .to_string(),
        );
    }
    let entry = &entries[raw];
    if let Some(reason) = &entry.unsafe_reason {
        return SpanVerdict::Unmanaged(reason.clone());
    }
    let lines = scan_lines(text);
    let mut replace: std::collections::BTreeMap<usize, Option<String>> =
        std::collections::BTreeMap::new();
    for doomed in entry.attach_line..=entry.last_field_line {
        replace.insert(doomed, None);
    }
    // Blank-line seam rule: the removal must not
    // leave a blank-line run at the seam, nor a
    // leading/trailing blank line the entry's
    // separator created. If a blank line precedes
    // the span and a blank line (or EOF) follows
    // it, the preceding blank is consumed too; at
    // the file's start, a following blank is
    // consumed instead.
    let before = entry.attach_line.checked_sub(1);
    let after = entry.last_field_line + 1;
    let is_blank = |idx: usize, lines: &[Line]| line_text(text, &lines[idx]).trim().is_empty();
    if let Some(b) = before {
        if is_blank(b, &lines) && (after >= lines.len() || is_blank(after, &lines)) {
            replace.insert(b, None);
        }
    } else if after < lines.len() && is_blank(after, &lines) {
        replace.insert(after, None);
    }
    let out = reassemble(text, &lines, &replace, &std::collections::BTreeMap::new());
    // The intended post-state is modeled on the
    // document: deleting the effective entry of a
    // duplicated name PROMOTES the shadowed
    // duplicate into the effective list — the
    // same result as deleting the block by hand —
    // so "list minus entry" would be the wrong
    // expectation.
    let intended = modeled_after_remove(text, raw);
    match effective(&out) {
        Ok((after_list, _)) if after_list == intended => SpanVerdict::Applied(out),
        Ok(_) => SpanVerdict::Unmanaged(
            "the post-write parse does not match the intended effective set".to_string(),
        ),
        Err(reason) => SpanVerdict::Unmanaged(format!(
            "the post-write parse cannot be verified: {reason}"
        )),
    }
}

// ---- The top-level selector line ----

/// The verdict of a selector-line rewrite or
/// clearing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectorVerdict {
    /// The write is proven: this is the file's
    /// new full text.
    Applied(String),
    /// The selector already names the target
    /// (rewrite only): nothing to write.
    AlreadyCurrent,
    /// The file states no selector (for a
    /// rewrite: none naming the expected old
    /// name; for a clearing: none at all).
    NotPresent,
    /// The selector line is not provable:
    /// nothing may be written.
    Unmanaged(String),
}

/// Locate the top-level `provider = "..."`
/// selector line: the unique bare-key `provider`
/// field line before the file's first table
/// header. More than one such line is
/// unprovable (the parser would reject the
/// duplicate key, but the writer does not rely
/// on that to guess).
fn selector_line(lines: &[Line], text: &str) -> Result<Option<usize>, String> {
    let mut found: Option<usize> = None;
    for (idx, line) in lines.iter().enumerate() {
        if line.start_state != LexState::Normal || line.start_depth != 0 {
            continue;
        }
        let content = line_text(text, line);
        if header_of(content).is_some() {
            break;
        }
        if field_key(content).as_deref() == Some("provider") {
            if found.is_some() {
                return Err(
                    "more than one top-level `provider` line — the selector cannot be proven"
                        .to_string(),
                );
            }
            found = Some(idx);
        }
    }
    Ok(found)
}

/// The byte span (within the line's content) of
/// the selector's string value token. Only
/// single-line basic and literal strings are
/// provable; anything else (a multi-line string,
/// a non-string) is not.
fn selector_value_span(content: &str) -> Option<(usize, usize)> {
    let eq = content.find('=')?;
    let rest = &content[eq + 1..];
    let lead = rest.len() - rest.trim_start().len();
    let vstart = eq + 1 + lead;
    let v = &content[vstart..];
    if v.starts_with("\"\"\"") || v.starts_with("'''") {
        return None;
    }
    if let Some(stripped) = v.strip_prefix('"') {
        let bytes = stripped.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 2,
                b'"' => return Some((vstart, vstart + 1 + i + 1)),
                _ => i += 1,
            }
        }
        None
    } else if let Some(stripped) = v.strip_prefix('\'') {
        let end = stripped.find('\'')?;
        Some((vstart, vstart + 1 + end + 1))
    } else {
        None
    }
}

/// Rewrite the selector line so it names `new`,
/// when it currently names `old`: only the value
/// token on the one line changes — the rest of
/// the line (indent, spacing, a trailing comment)
/// and every other byte survive. The verdict is
/// round-trip-verified against the parser: the
/// output's selector is `new` and its provider
/// list is unchanged.
pub fn span_rewrite_selector(text: &str, old: &str, new: &str) -> SelectorVerdict {
    let parsed = AiProviders::from_toml_str(text);
    match parsed.preferred.as_deref() {
        Some(name) if name == new => return SelectorVerdict::AlreadyCurrent,
        Some(name) if name == old => {}
        _ => return SelectorVerdict::NotPresent,
    }
    let lines = scan_lines(text);
    let Some(idx) = (match selector_line(&lines, text) {
        Ok(found) => found,
        Err(reason) => return SelectorVerdict::Unmanaged(reason),
    }) else {
        return SelectorVerdict::Unmanaged(
            "the parser reports a selector the scan cannot locate as one bare-key line"
                .to_string(),
        );
    };
    let content = line_text(text, &lines[idx]);
    let Some((vstart, vend)) = selector_value_span(content) else {
        return SelectorVerdict::Unmanaged(
            "the selector's value is not a single-line string the writer can rewrite"
                .to_string(),
        );
    };
    let new_content = format!(
        "{}{}{}",
        &content[..vstart],
        super::client::toml_basic_string(new),
        &content[vend..]
    );
    let mut replace: std::collections::BTreeMap<usize, Option<String>> =
        std::collections::BTreeMap::new();
    replace.insert(idx, Some(new_content));
    let out = reassemble(text, &lines, &replace, &std::collections::BTreeMap::new());
    let after = AiProviders::from_toml_str(&out);
    if after.preferred.as_deref() == Some(new) && after.list == parsed.list {
        SelectorVerdict::Applied(out)
    } else {
        SelectorVerdict::Unmanaged(
            "the post-write parse does not show the migrated selector".to_string(),
        )
    }
}

/// Clear the selector line (the file states no
/// top-level `provider` afterwards): the line is
/// deleted under the same blank-seam rule as an
/// entry removal. Round-trip-verified: the
/// output has no selector and an unchanged
/// provider list.
pub fn span_clear_selector(text: &str) -> SelectorVerdict {
    let parsed = AiProviders::from_toml_str(text);
    if parsed.preferred.is_none() {
        return SelectorVerdict::NotPresent;
    }
    let lines = scan_lines(text);
    let Some(idx) = (match selector_line(&lines, text) {
        Ok(found) => found,
        Err(reason) => return SelectorVerdict::Unmanaged(reason),
    }) else {
        return SelectorVerdict::Unmanaged(
            "the parser reports a selector the scan cannot locate as one bare-key line"
                .to_string(),
        );
    };
    let mut replace: std::collections::BTreeMap<usize, Option<String>> =
        std::collections::BTreeMap::new();
    replace.insert(idx, None);
    // The blank seam, as for an entry removal:
    // never leave a blank run where the line
    // stood, nor a leading blank it created.
    let is_blank = |i: usize, lines: &[Line]| line_text(text, &lines[i]).trim().is_empty();
    if idx > 0 {
        let after = idx + 1;
        if is_blank(idx - 1, &lines) && (after >= lines.len() || is_blank(after, &lines)) {
            replace.insert(idx - 1, None);
        }
    } else if lines.len() > 1 && is_blank(1, &lines) {
        replace.insert(1, None);
    }
    let out = reassemble(text, &lines, &replace, &std::collections::BTreeMap::new());
    let after = AiProviders::from_toml_str(&out);
    if after.preferred.is_none() && after.list == parsed.list {
        SelectorVerdict::Applied(out)
    } else {
        SelectorVerdict::Unmanaged(
            "the post-write parse does not show the cleared selector".to_string(),
        )
    }
}

// ---- `[[models]]` metadata entries ----

#[derive(Debug, Clone)]
struct ModelFieldSpan {
    line: usize,
    value_start: usize,
    value_end: usize,
}

#[derive(Debug, Clone)]
struct ModelEntrySpan {
    provider: String,
    model: String,
    header_line: usize,
    last_field_line: usize,
    fields: Vec<(String, ModelFieldSpan)>,
}

impl ModelEntrySpan {
    fn field(&self, key: &str) -> Option<&ModelFieldSpan> {
        self.fields.iter().find(|(name, _)| name == key).map(|(_, span)| span)
    }
}

fn model_fields_on_line(text: &str, line: &Line) -> Option<(String, ModelFieldSpan)> {
    let content = line_text(text, line);
    let key = field_key(content)?;
    let trimmed = content.trim_start();
    let eq = trimmed.find('=')?;
    let value_rel_start = eq + 1 + trimmed[eq + 1..].len() - trimmed[eq + 1..].trim_start().len();
    let prefix_len = content.len() - trimmed.len();
    let value_start = line.start + prefix_len + value_rel_start;
    let bytes = text.as_bytes();
    let mut value_end = value_start;
    while value_end < line.end - line.term_len
        && !matches!(bytes[value_end], b' ' | b'\t' | b'#' | b'\r' | b'\n')
    {
        value_end += 1;
    }
    Some((
        key,
        ModelFieldSpan {
            line: 0,
            value_start,
            value_end,
        },
    ))
}

fn scan_model_entries(text: &str) -> Result<Vec<ModelEntrySpan>, String> {
    let lines = scan_lines(text);
    let mut entries: Vec<ModelEntrySpan> = Vec::new();
    let mut start_line: Option<usize> = None;
    let finish = |start: usize, end: usize, out: &mut Vec<ModelEntrySpan>| -> Result<(), String> {
        let block_start = lines[start].start;
        let block_end = lines[end].end;
        let block = &text[block_start..block_end];
        let root: toml::Value = toml::from_str(block)
            .map_err(|_| "a [[models]] entry is not valid TOML".to_string())?;
        let parsed = root
            .get("models")
            .and_then(|v| v.as_array())
            .and_then(|entries| entries.first())
            .ok_or_else(|| "a [[models]] entry did not parse into the models array".to_string())?;
        let provider = parsed
            .get("provider")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "a [[models]] entry lacks a readable provider".to_string())?
            .to_string();
        let model = parsed
            .get("model")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "a [[models]] entry lacks a readable model".to_string())?
            .to_string();
        if parsed
            .get("context_window")
            .and_then(|v| v.as_integer())
            .is_none()
        {
            return Err("a [[models]] entry lacks a readable context_window".to_string());
        }
        let mut fields: Vec<(String, ModelFieldSpan)> = Vec::new();
        for idx in start + 1..=end {
            let line = &lines[idx];
            if line.start_state != LexState::Normal || line.start_depth != 0 {
                continue;
            }
            let Some((key, mut span)) = model_fields_on_line(text, line) else {
                continue;
            };
            if key.starts_with("[[") || key.starts_with('[') {
                continue;
            }
            span.line = idx;
            if fields.iter().any(|(existing, _)| existing == &key) {
                return Err(format!("a [[models]] entry repeats field `{key}`"));
            }
            fields.push((key, span));
        }
        for required in ["provider", "model", "context_window"] {
            if !fields.iter().any(|(key, _)| key == required) {
                return Err(format!(
                    "a [[models]] entry's `{required}` field is not locatable as a bare-key line"
                ));
            }
        }
        let last_field_line = fields
            .iter()
            .map(|(_, span)| span.line)
            .max()
            .unwrap_or(start);
        out.push(ModelEntrySpan {
            provider,
            model,
            header_line: start,
            last_field_line,
            fields,
        });
        Ok(())
    };
    for (idx, line) in lines.iter().enumerate() {
        let content = line_text(text, line);
        let is_header_line = line.start_state == LexState::Normal
            && line.start_depth == 0
            && content.trim_start().starts_with('[');
        if !is_header_line {
            continue;
        }
        let trimmed = content.trim_start();
        let is_models = trimmed
            .strip_prefix("[[models]]")
            .is_some_and(|rest| rest.trim_start().is_empty() || rest.trim_start().starts_with('#'));
        if let Some(start) = start_line.take() {
            finish(start, idx.saturating_sub(1), &mut entries)?;
        }
        if is_models {
            start_line = Some(idx);
        }
    }
    if let Some(start) = start_line {
        let mut end = lines.len().saturating_sub(1);
        // Trailing blank lines are not part of the entry's field span.
        while end > start && line_text(text, &lines[end]).trim().is_empty() {
            end -= 1;
        }
        finish(start, end, &mut entries)?;
    }
    Ok(entries)
}

/// Insert or update one `[[models]]` provider/model/context_window entry.
/// `detected_comment` is the trailing comment body for a lazily detected
/// entry (`detected YYYY-MM-DD`); with one, an existing entry always wins
/// and is left untouched. With `None`, an existing entry is updated in
/// place (its trailing detection marker is retired) and comments outside
/// the value span are preserved.
pub fn upsert_model_metadata(
    text: &str,
    provider: &str,
    model: &str,
    context_window: u64,
    detected_comment: Option<&str>,
) -> SpanVerdict {
    let entries = match scan_model_entries(text) {
        Ok(entries) => entries,
        Err(reason) => return SpanVerdict::Unmanaged(reason),
    };
    let existing = entries
        .iter()
        .position(|entry| entry.provider == provider && entry.model == model);
    if let Some(index) = existing {
        if detected_comment.is_some() {
            return SpanVerdict::AlreadyApplied;
        }
        let entry = &entries[index];
        let lines = scan_lines(text);
        let Some(field) = entry.field("context_window") else {
            return SpanVerdict::Unmanaged(
                "the existing [[models]] entry has no locatable context_window".to_string(),
            );
        };
        let line = &lines[field.line];
        let content_end = line.end - line.term_len;
        let old = &text[field.value_start..field.value_end];
        let same_value = old == context_window.to_string();
        let tail = &text[field.value_end..content_end];
        let comment_rel = tail.find('#');
        let detected_comment_span = comment_rel.and_then(|rel| {
            let start = field.value_end + rel;
            let comment = &text[start..content_end];
            comment.trim_start().starts_with("# detected").then_some((start, content_end))
        });
        if same_value && detected_comment_span.is_none() {
            return SpanVerdict::AlreadyApplied;
        }
        let mut out = text.to_string();
        if let Some((start, end)) = detected_comment_span {
            out.replace_range(start..end, "");
        }
        out.replace_range(
            field.value_start..field.value_end,
            &context_window.to_string(),
        );
        return verify_model_upsert(out, provider, model, context_window, false);
    }
    let block = format!(
        "[[models]]\nprovider = {}\nmodel = {}\ncontext_window = {}{}\n",
        super::statefile::basic_string(provider),
        super::statefile::basic_string(model),
        context_window,
        detected_comment
            .map(|comment| format!(" # {comment}"))
            .unwrap_or_default()
    );
    let mut out = text.to_string();
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
    }
    out.push_str(&block);
    verify_model_upsert(
        out,
        provider,
        model,
        context_window,
        detected_comment.is_some(),
    )
}

fn verify_model_upsert(
    out: String,
    provider: &str,
    model: &str,
    context_window: u64,
    detected: bool,
) -> SpanVerdict {
    match AiProviders::from_toml_str_checked(&out) {
        Ok(parsed) => {
            if parsed.context_window_for(provider, model) == Some(context_window)
                && (!detected || parsed.context_window_detected(provider, model))
            {
                SpanVerdict::Applied(out)
            } else {
                SpanVerdict::Unmanaged(
                    "the post-write parse does not carry the intended [[models]] entry"
                        .to_string(),
                )
            }
        }
        Err(reason) => SpanVerdict::Unmanaged(format!(
            "the post-write config cannot be verified: {reason}"
        )),
    }
}

/// Remove the `[[models]]` entry for an exact provider+model pair.
/// Removing an absent pair is already applied; comments outside the
/// removed block are preserved.
pub fn remove_model_metadata(text: &str, provider: &str, model: &str) -> SpanVerdict {
    let entries = match scan_model_entries(text) {
        Ok(entries) => entries,
        Err(reason) => return SpanVerdict::Unmanaged(reason),
    };
    let Some(entry) = entries
        .iter()
        .find(|entry| entry.provider == provider && entry.model == model)
    else {
        return SpanVerdict::AlreadyApplied;
    };
    let lines = scan_lines(text);
    let start = entry.header_line;
    let end = entry.last_field_line;
    let mut remove_start = lines[start].start;
    let mut remove_end = lines[end].end;
    let is_blank = |idx: usize| line_text(text, &lines[idx]).trim().is_empty();
    if start > 0 && is_blank(start - 1) && (end + 1 >= lines.len() || is_blank(end + 1)) {
        remove_start = lines[start - 1].start;
    } else if start == 0 && end + 1 < lines.len() && is_blank(end + 1) {
        remove_end = lines[end + 1].end;
    }
    let mut out = text.to_string();
    out.replace_range(remove_start..remove_end, "");
    match AiProviders::from_toml_str_checked(&out) {
        Ok(parsed) if parsed.context_window_for(provider, model).is_none() => {
            SpanVerdict::Applied(out)
        }
        Ok(_) => SpanVerdict::Unmanaged(
            "the post-write parse still carries the removed [[models]] entry".to_string(),
        ),
        Err(reason) => SpanVerdict::Unmanaged(format!(
            "the post-write config cannot be verified: {reason}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::super::client::AI_TEMPLATE;
    use super::*;

    fn applied(v: SpanVerdict) -> String {
        match v {
            SpanVerdict::Applied(text) => text,
            other => panic!("expected Applied, got {other:?}"),
        }
    }

    fn parsed_list(text: &str) -> Vec<Provider> {
        AiProviders::from_toml_str(text).list
    }

    /// The span property: `output` carries
    /// `input`'s bytes before `span_start` and
    /// from `span_end` on, verbatim.
    fn assert_outside_span(input: &str, output: &str, span_start: usize, span_end: usize) {
        assert!(
            output.starts_with(&input[..span_start]),
            "bytes before the span changed"
        );
        assert!(
            output.ends_with(&input[span_end..]),
            "bytes after the span changed"
        );
    }

    #[test]
    fn a6f3_template_edit_and_remove_preserve_everything_else() {
        let entries = scan(AI_TEMPLATE).unwrap();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        // The "# Shown in the panel..." comment
        // sits AFTER the header (inside the
        // entry); the line above the header is
        // blank, so nothing attaches.
        assert_eq!(entry.attach_line, entry.header_line);
        let lines = scan_lines(AI_TEMPLATE);
        let current = parsed_list(AI_TEMPLATE)[0].clone();
        assert_eq!(current.name, "OpenRouter");

        // Edit: only the model changes.
        let mut target = current.clone();
        target.model = "vendor/other:free".to_string();
        let out = applied(span_edit(AI_TEMPLATE, "OpenRouter", &target));
        assert_outside_span(
            AI_TEMPLATE,
            &out,
            lines[entry.header_line].start,
            lines[entry.last_field_line].end,
        );
        assert!(out.contains("# Shown in the panel's provider switcher."));
        assert!(out.contains("# A keyless local provider looks like this (uncomment"));
        assert!(out.contains("model = \"vendor/other:free\""));
        assert_eq!(parsed_list(&out), vec![target]);

        // Remove: the entry goes; the [gevcard]
        // table and the trailing documentation
        // block survive verbatim.
        let out = applied(span_remove(AI_TEMPLATE, &current));
        let blank_before = entry.header_line - 1;
        assert!(line_text(AI_TEMPLATE, &lines[blank_before]).trim().is_empty());
        let expected = format!(
            "{}{}",
            &AI_TEMPLATE[..lines[blank_before].start],
            &AI_TEMPLATE[lines[entry.last_field_line].end..]
        );
        assert_eq!(out, expected);
        assert!(out.contains("[gevcard]\nstorage = \"auto\""));
        assert!(out.contains("# A keyless local provider looks like this (uncomment"));
        assert!(scan(&out).unwrap().is_empty());
        assert_eq!(parsed_list(&out), vec![Provider::default_openrouter()]);
    }

    const HAND: &str = r##"# My providers — hand maintained.

provider = "Two"
x_top_unknown = 42

[[providers]]
# the main one
name = "One"
model = "one/m1"
base_url = "https://one.example/v1"
api_key_env = "ONE_KEY"

# Two is the backup.
# It lives in eu.
[[providers]]
name = "Two"
base_url = "https://two.example/v1"
x_custom = "keep me"
model = "two/m2"
api_key_env = ""

# a detached note about nothing

[[providers]]
name = "Three"
base_url = "https://three.example/v1"
model = "three/m3"
"##;

    #[test]
    fn a6f3_hand_edited_file_and_the_comment_block_rule() {
        let list = parsed_list(HAND);
        assert_eq!(list.len(), 3);

        // Edit a reordered entry: the line is
        // replaced in place, order and comments
        // untouched.
        let mut one = list[0].clone();
        one.model = "one/m2".to_string();
        let out = applied(span_edit(HAND, "One", &one));
        let expected = HAND.replace("model = \"one/m1\"", "model = \"one/m2\"");
        assert_eq!(out, expected);

        // Edit Two's endpoint: only that line
        // moves; the unknown x_custom line is
        // verbatim.
        let mut two = list[1].clone();
        two.base_url = "https://two-eu.example/v1".to_string();
        let out = applied(span_edit(HAND, "Two", &two));
        let expected = HAND.replace(
            "base_url = \"https://two.example/v1\"",
            "base_url = \"https://two-eu.example/v1\"",
        );
        assert_eq!(out, expected);
        assert!(out.contains("x_custom = \"keep me\""));

        // Remove Two: its comment block is
        // blank-detached from the entry above, so
        // it is attached and goes with the entry;
        // the blank-separated note survives;
        // exactly one blank line remains at the
        // seam.
        let out = applied(span_remove(HAND, &list[1]));
        let expected = r##"# My providers — hand maintained.

provider = "Two"
x_top_unknown = 42

[[providers]]
# the main one
name = "One"
model = "one/m1"
base_url = "https://one.example/v1"
api_key_env = "ONE_KEY"

# a detached note about nothing

[[providers]]
name = "Three"
base_url = "https://three.example/v1"
model = "three/m3"
"##;
        assert_eq!(out, expected);
        assert_eq!(parsed_list(&out), vec![list[0].clone(), list[2].clone()]);
    }

    #[test]
    fn a6f3_ambiguous_comment_attachment_is_preserved() {
        // The A6f-1 probe's pinned edge, under the
        // A6f-3 amendment: the comment abuts the
        // foreign table's field line above it, so
        // it may be that table's trailing note —
        // attachment is ambiguous and the comment
        // is PRESERVED. (The probe's mechanical
        // rule removed it; Jojo's safeguard 4
        // reversed that trade for the production
        // writer.)
        let text = "[hand_table]\nowner = \"me\"\n# trailing note about the table above\n[[providers]]\nname = \"Victim\"\nbase_url = \"https://victim.example/v1\"\nmodel = \"victim/m\"\n\n[[providers]]\nname = \"Keeper\"\nbase_url = \"https://keeper.example/v1\"\nmodel = \"keeper/m\"\n";
        let list = parsed_list(text);
        let out = applied(span_remove(text, &list[0]));
        let expected = "[hand_table]\nowner = \"me\"\n# trailing note about the table above\n\n[[providers]]\nname = \"Keeper\"\nbase_url = \"https://keeper.example/v1\"\nmodel = \"keeper/m\"\n";
        assert_eq!(out, expected);
        assert_eq!(parsed_list(&out), vec![list[1].clone()]);

        // The same ambiguity one entry down: a
        // comment abutting the PREVIOUS entry's
        // last field line is preserved too.
        let text = "[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\nmodel = \"one/m\"\n# note that may belong to One\n[[providers]]\nname = \"Two\"\nbase_url = \"https://two.example/v1\"\nmodel = \"two/m\"\n";
        let list = parsed_list(text);
        let out = applied(span_remove(text, &list[1]));
        let expected = "[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\nmodel = \"one/m\"\n# note that may belong to One\n";
        assert_eq!(out, expected);
        assert_eq!(parsed_list(&out), vec![list[0].clone()]);
    }

    const GEVCARD: &str = r##"[gevcard]
storage = "auto"
backend = "file"

[[providers]]
name = "Stored"
base_url = "https://stored.example/v1"
api_key_env = ""
auth = "stored"
credential = "stored-main"
model = "stored/m1"

[[providers]]
name = "Plain"
base_url = "https://plain.example/v1"
api_key_env = "PLAIN_KEY"
model = "plain/m1"
"##;

    #[test]
    fn a6f3_post_a6e_stored_entry_edits() {
        let list = parsed_list(GEVCARD);
        assert_eq!(list[0].auth, AuthMethod::Stored);

        // Re-point the credential reference: only
        // the credential line changes.
        let mut target = list[0].clone();
        target.credential = "stored-alt".to_string();
        let out = applied(span_edit(GEVCARD, "Stored", &target));
        let expected = GEVCARD.replace(
            "credential = \"stored-main\"",
            "credential = \"stored-alt\"",
        );
        assert_eq!(out, expected);
        assert_eq!(parsed_list(&out)[0], target);

        // Switch stored -> env: the auth and
        // credential lines are deleted, the
        // api_key_env line is replaced.
        let mut target = list[0].clone();
        target.auth = AuthMethod::Env;
        target.api_key_env = "STORED_KEY".to_string();
        target.credential = String::new();
        let out = applied(span_edit(GEVCARD, "Stored", &target));
        let expected = r##"[gevcard]
storage = "auto"
backend = "file"

[[providers]]
name = "Stored"
base_url = "https://stored.example/v1"
api_key_env = "STORED_KEY"
model = "stored/m1"

[[providers]]
name = "Plain"
base_url = "https://plain.example/v1"
api_key_env = "PLAIN_KEY"
model = "plain/m1"
"##;
        assert_eq!(out, expected);
        assert_eq!(parsed_list(&out)[0], target);

        // Remove the last entry: the preceding
        // blank is consumed at the EOF seam.
        let out = applied(span_remove(GEVCARD, &list[1]));
        let expected = r##"[gevcard]
storage = "auto"
backend = "file"

[[providers]]
name = "Stored"
base_url = "https://stored.example/v1"
api_key_env = ""
auth = "stored"
credential = "stored-main"
model = "stored/m1"
"##;
        assert_eq!(out, expected);
    }

    const UNKNOWN: &str = r##"[[providers]]
name = "First"
base_url = "https://first.example/v1"
x_unknown_in_entry = [1, 2]
model = "first/m1"

[[providers]]
name = "Second"
base_url = "https://second.example/v1"
model = "second/m2"

[hand_table]
owner = "me"
note = "do not touch"
"##;

    #[test]
    fn a6f3_unknown_fields_and_a_following_table() {
        let list = parsed_list(UNKNOWN);
        let mut target = list[0].clone();
        target.model = "first/m2".to_string();
        let out = applied(span_edit(UNKNOWN, "First", &target));
        let expected = UNKNOWN.replace("model = \"first/m1\"", "model = \"first/m2\"");
        assert_eq!(out, expected);
        assert!(out.contains("x_unknown_in_entry = [1, 2]"));
        assert!(out.contains("[hand_table]\nowner = \"me\"\nnote = \"do not touch\""));

        // Remove the first entry (at BOF, the
        // following blank is consumed): the rest
        // of the file is byte-identical.
        let out = applied(span_remove(UNKNOWN, &list[0]));
        let expected = r##"[[providers]]
name = "Second"
base_url = "https://second.example/v1"
model = "second/m2"

[hand_table]
owner = "me"
note = "do not touch"
"##;
        assert_eq!(out, expected);
    }

    const MULTILINE: &str = r##"system_prompt_extra = """
be terse.
[notes]
name = "Fake"
"""

[[providers]]
name = "Multi"
base_url = "https://multi.example/v1"
model = """
multi/line1
base_url = "https://decoy.example/v1"
"""

[[providers]]
name = "After"
base_url = "https://after.example/v1"
model = "after/m1"
"##;

    #[test]
    fn a6f3_multi_line_strings_do_not_confuse_the_scan() {
        let entries = scan(MULTILINE).unwrap();
        assert_eq!(entries.len(), 2);
        let list = parsed_list(MULTILINE);
        assert_eq!(list.len(), 2);
        assert!(list[0].model.contains("https://decoy.example/v1"));

        let mut target = list[0].clone();
        target.base_url = "https://multi2.example/v1".to_string();
        let out = applied(span_edit(MULTILINE, "Multi", &target));
        let expected = MULTILINE.replace(
            "base_url = \"https://multi.example/v1\"",
            "base_url = \"https://multi2.example/v1\"",
        );
        assert_eq!(out, expected);
        assert_eq!(parsed_list(&out)[0], target);

        let mut target = list[1].clone();
        target.model = "after/m2".to_string();
        let out = applied(span_edit(MULTILINE, "After", &target));
        let expected = MULTILINE.replace(
            "model = \"after/m1\"",
            "model = \"after/m2\"",
        );
        assert_eq!(out, expected);
    }

    const DUPES: &str = r##"[[providers]]
name = "Dup"
base_url = "https://first.example/v1"
model = "first/m"

[[providers]]
name = "Dup"
base_url = "https://second.example/v1"
model = "second/m"

[[providers]]
name = "Other"
base_url = "https://other.example/v1"
model = "other/m"
"##;

    #[test]
    fn a6f3_duplicate_names_target_the_effective_entry() {
        let list = parsed_list(DUPES);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].base_url, "https://first.example/v1");

        let mut target = list[0].clone();
        target.model = "first/m2".to_string();
        let out = applied(span_edit(DUPES, "Dup", &target));
        let expected = DUPES.replace("model = \"first/m\"", "model = \"first/m2\"");
        assert_eq!(out, expected);
        assert!(out.contains("base_url = \"https://second.example/v1\"\nmodel = \"second/m\""));

        // Removing the effective Dup promotes the
        // shadowed one.
        let out = applied(span_remove(DUPES, &list[0]));
        let expected = r##"[[providers]]
name = "Dup"
base_url = "https://second.example/v1"
model = "second/m"

[[providers]]
name = "Other"
base_url = "https://other.example/v1"
model = "other/m"
"##;
        assert_eq!(out, expected);
        let after = parsed_list(&out);
        assert_eq!(after[0].base_url, "https://second.example/v1");

        // A retry of the same removal resolves
        // AlreadyApplied by parsed state and does
        // NOT remove the promoted duplicate.
        assert_eq!(span_remove(&out, &list[0]), SpanVerdict::AlreadyApplied);
    }

    const ENTANGLED: &str = r##"[[providers]]
name = "Stuck"
base_url = "https://stuck.example/v1"
model = "stuck/m"
[hand_table]
owner = "me"
[[providers]]
name = "Next"
base_url = "https://next.example/v1"
model = "next/m"
"##;

    #[test]
    fn a6f3_entry_entangled_with_a_following_table() {
        let list = parsed_list(ENTANGLED);
        let mut target = list[0].clone();
        target.model = "stuck/m2".to_string();
        let out = applied(span_edit(ENTANGLED, "Stuck", &target));
        let expected = ENTANGLED.replace("model = \"stuck/m\"", "model = \"stuck/m2\"");
        assert_eq!(out, expected);
        assert!(out.contains("[hand_table]\nowner = \"me\""));

        let out = applied(span_remove(ENTANGLED, &list[0]));
        let expected = r##"[hand_table]
owner = "me"
[[providers]]
name = "Next"
base_url = "https://next.example/v1"
model = "next/m"
"##;
        assert_eq!(out, expected);
    }

    #[test]
    fn a6f3_crlf_and_missing_final_newline() {
        let crlf = "[[providers]]\r\nname = \"A\"\r\nbase_url = \"https://a.example/v1\"\r\nmodel = \"a/m\"\r\n\r\n[[providers]]\r\nname = \"B\"\r\nbase_url = \"https://b.example/v1\"\r\nmodel = \"b/m\"\r\n";
        let list = parsed_list(crlf);
        let mut target = list[0].clone();
        target.model = "a/m2".to_string();
        let out = applied(span_edit(crlf, "A", &target));
        let expected = crlf.replace("model = \"a/m\"", "model = \"a/m2\"");
        assert_eq!(out, expected);
        assert!(
            !out.replace("\r\n", "").contains('\n'),
            "a bare LF appeared in a CRLF file"
        );

        let no_final = "[[providers]]\nname = \"A\"\nbase_url = \"https://a.example/v1\"\nmodel = \"a/m\"";
        let list = parsed_list(no_final);
        let mut target = list[0].clone();
        target.model = "a/m2".to_string();
        let out = applied(span_edit(no_final, "A", &target));
        assert_eq!(out, no_final.replace("model = \"a/m\"", "model = \"a/m2\""));
        assert!(!out.ends_with('\n'), "a final newline was invented");
    }

    const INVALID_FIRST: &str = r##"[[providers]]
name = "Dup"
model = "no-endpoint/m"

[[providers]]
name = "Dup"
base_url = "https://real.example/v1"
model = "real/m"
"##;

    #[test]
    fn a6f3_invalid_first_duplicate_targets_the_effective_entry() {
        let list = parsed_list(INVALID_FIRST);
        assert_eq!(list.len(), 1);
        let mut target = list[0].clone();
        target.model = "real/m2".to_string();
        let out = applied(span_edit(INVALID_FIRST, "Dup", &target));
        let expected = INVALID_FIRST.replace("model = \"real/m\"", "model = \"real/m2\"");
        assert_eq!(out, expected);
        assert!(out.starts_with("[[providers]]\nname = \"Dup\"\nmodel = \"no-endpoint/m\"\n"));
    }

    #[test]
    fn a6f3_inline_and_flat_shapes_are_unmanaged() {
        let inline = "providers = [{ name = \"Inline\", base_url = \"https://inline.example/v1\", model = \"inline/m\" }]\n";
        let list = parsed_list(inline);
        assert_eq!(list.len(), 1);
        let mut target = list[0].clone();
        target.model = "inline/m2".to_string();
        assert!(matches!(
            span_edit(inline, "Inline", &target),
            SpanVerdict::Unmanaged(_)
        ));
        assert!(matches!(
            span_remove(inline, &list[0]),
            SpanVerdict::Unmanaged(_)
        ));

        let flat = "base_url = \"https://flat.example/v1\"\nmodel = \"flat/m\"\napi_key_env = \"FLAT_KEY\"\n";
        let list = parsed_list(flat);
        assert_eq!(list[0].name, "default");
        let mut target = list[0].clone();
        target.model = "flat/m2".to_string();
        assert!(matches!(
            span_edit(flat, "default", &target),
            SpanVerdict::Unmanaged(_)
        ));
        assert!(matches!(
            span_remove(flat, &list[0]),
            SpanVerdict::Unmanaged(_)
        ));
    }

    #[test]
    fn a6f3_auth_companion_rule_and_field_insertion() {
        // Changing api_key_env must not silently
        // change the effective method: with no
        // explicit auth line, emptying the
        // variable would flip env -> none, so the
        // writer writes the current method
        // explicitly.
        let comp = "[[providers]]\nname = \"Comp\"\nbase_url = \"https://comp.example/v1\"\napi_key_env = \"COMP_KEY\"\nmodel = \"comp/m\"\n";
        let list = parsed_list(comp);
        assert_eq!(list[0].auth, AuthMethod::Env);
        let mut target = list[0].clone();
        target.api_key_env = String::new();
        let out = applied(span_edit(comp, "Comp", &target));
        let expected = "[[providers]]\nname = \"Comp\"\nbase_url = \"https://comp.example/v1\"\napi_key_env = \"\"\nauth = \"env\"\nmodel = \"comp/m\"\n";
        assert_eq!(out, expected);
        assert_eq!(parsed_list(&out)[0], target);

        // A field the entry lacks is inserted
        // after the last preceding field, in the
        // entry's canonical order.
        let nomodel = "[[providers]]\nname = \"NoModel\"\nbase_url = \"https://nomodel.example/v1\"\napi_key_env = \"NM_KEY\"\n";
        let list = parsed_list(nomodel);
        let mut target = list[0].clone();
        target.model = "nm/m".to_string();
        let out = applied(span_edit(nomodel, "NoModel", &target));
        let expected = "[[providers]]\nname = \"NoModel\"\nbase_url = \"https://nomodel.example/v1\"\napi_key_env = \"NM_KEY\"\nmodel = \"nm/m\"\n";
        assert_eq!(out, expected);
        assert_eq!(parsed_list(&out)[0], target);
    }

    #[test]
    fn a6f3_already_applied_is_a_parsed_state_comparison() {
        let list = parsed_list(HAND);
        let mut two = list[1].clone();
        two.base_url = "https://two-eu.example/v1".to_string();
        let out = applied(span_edit(HAND, "Two", &two));
        assert_eq!(span_edit(&out, "Two", &two), SpanVerdict::AlreadyApplied);
        let cosmetically_different = out.replace(
            "# Two is the backup.",
            "# Two is the backup, obviously.",
        );
        assert_ne!(cosmetically_different, out);
        assert_eq!(
            span_edit(&cosmetically_different, "Two", &two),
            SpanVerdict::AlreadyApplied
        );
        // A rename that already landed: the old
        // name is gone, the target itself is in
        // the list.
        let mut renamed = list[1].clone();
        renamed.name = "TwoEU".to_string();
        renamed.base_url = "https://two-eu.example/v1".to_string();
        let out2 = applied(span_edit(HAND, "Two", &renamed));
        assert_eq!(
            span_edit(&out2, "Two", &renamed),
            SpanVerdict::AlreadyApplied
        );
    }

    #[test]
    fn a6f3_quoted_key_entry_is_unmanaged_but_its_neighbour_is_not() {
        let text = "[[providers]]\n\"name\" = \"Quoted\"\nbase_url = \"https://quoted.example/v1\"\nmodel = \"quoted/m\"\n\n[[providers]]\nname = \"Plain\"\nbase_url = \"https://plain.example/v1\"\nmodel = \"plain/m\"\n";
        let list = parsed_list(text);
        assert_eq!(list.len(), 2);
        let mut target = list[0].clone();
        target.model = "quoted/m2".to_string();
        match span_edit(text, "Quoted", &target) {
            SpanVerdict::Unmanaged(reason) => {
                assert!(reason.contains("name"), "reason should name the field: {reason}");
            }
            other => panic!("expected Unmanaged for the quoted-key entry, got {other:?}"),
        }
        assert!(matches!(
            span_remove(text, &list[0]),
            SpanVerdict::Unmanaged(_)
        ));
        let mut target = list[1].clone();
        target.model = "plain/m2".to_string();
        let out = applied(span_edit(text, "Plain", &target));
        assert_eq!(out, text.replace("model = \"plain/m\"", "model = \"plain/m2\""));
        assert!(out.contains("\"name\" = \"Quoted\""));
    }

    // ---- The selector line ----

    #[test]
    fn a6f3_selector_rewrite_changes_only_the_value_token() {
        // HAND's selector names "Two"; a trailing
        // comment and the unknown top-level key
        // survive; the provider list is unchanged.
        let verdict = span_rewrite_selector(HAND, "Two", "TwoEU");
        let SelectorVerdict::Applied(out) = verdict else {
            panic!("expected Applied, got {verdict:?}");
        };
        let expected = HAND.replace("provider = \"Two\"", "provider = \"TwoEU\"");
        assert_eq!(out, expected);
        assert_eq!(
            AiProviders::from_toml_str(&out).preferred.as_deref(),
            Some("TwoEU")
        );
        assert_eq!(parsed_list(&out), parsed_list(HAND));

        // Already migrated: a parsed-state
        // verdict, no write.
        assert_eq!(
            span_rewrite_selector(&out, "Two", "TwoEU"),
            SelectorVerdict::AlreadyCurrent
        );
        // A selector naming a different provider is
        // not this operation's to touch.
        assert_eq!(
            span_rewrite_selector(HAND, "One", "OneEU"),
            SelectorVerdict::NotPresent
        );
        // No selector at all.
        assert_eq!(
            span_rewrite_selector(GEVCARD, "Stored", "StoredEU"),
            SelectorVerdict::NotPresent
        );

        // A trailing comment on the selector line
        // itself survives the rewrite (only the
        // value token is replaced).
        let text = "provider = \"A\" # the default choice\n\n[[providers]]\nname = \"A\"\nbase_url = \"https://a.example/v1\"\nmodel = \"a/m\"\n";
        let SelectorVerdict::Applied(out) = span_rewrite_selector(text, "A", "B") else {
            panic!("expected Applied");
        };
        assert_eq!(
            out,
            "provider = \"B\" # the default choice\n\n[[providers]]\nname = \"A\"\nbase_url = \"https://a.example/v1\"\nmodel = \"a/m\"\n"
        );
    }

    #[test]
    fn a6f3_selector_clear_removes_the_line_and_keeps_the_seam() {
        let SelectorVerdict::Applied(out) = span_clear_selector(HAND) else {
            panic!("expected Applied");
        };
        let expected = HAND.replace("provider = \"Two\"\n", "");
        assert_eq!(out, expected);
        let parsed = AiProviders::from_toml_str(&out);
        assert_eq!(parsed.preferred, None);
        assert_eq!(parsed.list, parsed_list(HAND));

        // No selector: nothing to clear.
        assert_eq!(span_clear_selector(GEVCARD), SelectorVerdict::NotPresent);

        // The seam rule: a selector between two
        // blanks does not leave a blank run.
        let text = "preset_note = \"x\"\n\nprovider = \"A\"\n\n[[providers]]\nname = \"A\"\nbase_url = \"https://a.example/v1\"\nmodel = \"a/m\"\n";
        let SelectorVerdict::Applied(out) = span_clear_selector(text) else {
            panic!("expected Applied");
        };
        assert_eq!(
            out,
            "preset_note = \"x\"\n\n[[providers]]\nname = \"A\"\nbase_url = \"https://a.example/v1\"\nmodel = \"a/m\"\n"
        );

        // A quoted-key selector parses but cannot
        // be located as a bare-key line: Unmanaged.
        let text = "\"provider\" = \"A\"\n\n[[providers]]\nname = \"A\"\nbase_url = \"https://a.example/v1\"\nmodel = \"a/m\"\n";
        assert_eq!(
            AiProviders::from_toml_str(text).preferred.as_deref(),
            Some("A")
        );
        assert!(matches!(
            span_clear_selector(text),
            SelectorVerdict::Unmanaged(_)
        ));
        assert!(matches!(
            span_rewrite_selector(text, "A", "B"),
            SelectorVerdict::Unmanaged(_)
        ));
    }
}

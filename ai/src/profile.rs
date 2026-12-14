//! Named configuration profiles (C1): the typed schema,
//! strict validation, two-regime resolution, and atomic
//! persistence for `profiles/<name>.toml` under the
//! configuration root.
//!
//! The two regimes (assessment §9.2):
//!
//! - The built-in `default` profile has no file and
//!   resolves exactly as gev always has — the legacy
//!   walk over `ai.toml` plus the state slice
//!   ([`crate::client::AiProviders::resolve_for_use`]).
//! - A named profile is a CLOSED resolution: provider
//!   and model selection, the user system-prompt layer
//!   and the context policy come from the profile alone.
//!   Mutable global behavioral state — the remembered
//!   state pick, the remembered per-provider model
//!   overrides, and `ai.toml`'s selector /
//!   `system_prompt_extra` / `context_policy` — is never
//!   consulted. Shared infrastructure still applies:
//!   provider *definitions* (endpoint, auth, credential
//!   reference), the credential store, and the
//!   removal/auth-rejection selection blocks.
//!
//! A profile file can never carry key material: the
//! schema is a four-key whitelist, strictly validated
//! (D7 — an unknown key makes the profile malformed).

use std::path::{Path, PathBuf};

use crate::aistate::AiSlice;
use crate::client::{config_for, AiConfig, AiProviders, ContextPolicy};
use crate::persist::{self, TransactOpts};

/// The built-in profile's name. Reserved: no file in
/// `profiles/` may use it.
pub const DEFAULT_PROFILE: &str = "default";

/// A frontend that can hold a profile assignment.
/// Assignments are per-frontend records in the state
/// file's AI slice (D2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frontend {
    Cli,
    Editor,
}

impl Frontend {
    /// The state-file key recording this frontend's
    /// remembered profile assignment.
    pub fn assignment_key(&self) -> &'static str {
        match self {
            Frontend::Cli => "profile_cli",
            Frontend::Editor => "profile_editor",
        }
    }

    /// The plain-words frontend name for messages.
    pub fn label(&self) -> &'static str {
        match self {
            Frontend::Cli => "gev",
            Frontend::Editor => "gev-editor",
        }
    }
}

/// One named profile: the four behavioral fields, each
/// optional in the file. Under the closed regime an
/// absent field takes its intrinsic default (see
/// [`resolve_profile_config`]), never a legacy value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Profile {
    pub name: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub system_prompt_extra: Option<String>,
    pub context_policy: Option<ContextPolicy>,
}

impl Profile {
    /// The built-in default profile: no fields set, no
    /// file behind it.
    pub fn builtin_default() -> Profile {
        Profile {
            name: DEFAULT_PROFILE.to_string(),
            ..Profile::default()
        }
    }

    pub fn is_default(&self) -> bool {
        self.name == DEFAULT_PROFILE
    }
}

/// Where a profile's definition came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileSource {
    Builtin,
    File,
}

impl ProfileSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProfileSource::Builtin => "builtin",
            ProfileSource::File => "file",
        }
    }
}

/// Why a profile could not be loaded or used. Every
/// variant is a refusal before dispatch (D4): no
/// fallback to another profile ever happens implicitly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    /// The name violates the grammar or is a Windows
    /// reserved device name (C1.3).
    InvalidName { name: String, reason: String },
    /// `default` names the built-in; it cannot be
    /// created, overwritten or removed as a file.
    ReservedName,
    /// The name is valid but no file exists for it.
    NotFound { name: String, path: PathBuf },
    /// The file exists but fails strict validation.
    Malformed { name: String, reason: String },
    /// The file (or its directory) resolves through a
    /// symlink to a target outside the profiles
    /// directory (C1.3 containment).
    Escapes { name: String },
    /// A create named a profile that already exists.
    AlreadyExists { name: String },
    /// An underlying I/O or persistence failure.
    Io(String),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProfileError::InvalidName { name, reason } => {
                write!(f, "invalid profile name '{name}': {reason}")
            }
            ProfileError::ReservedName => {
                write!(f, "'default' is the built-in profile and has no file")
            }
            ProfileError::NotFound { name, path } => write!(
                f,
                "profile '{name}' does not exist (no file at {})",
                path.display()
            ),
            ProfileError::Malformed { name, reason } => {
                write!(f, "profile '{name}' is malformed: {reason}")
            }
            ProfileError::Escapes { name } => write!(
                f,
                "profile '{name}' resolves outside the profiles directory and was refused"
            ),
            ProfileError::AlreadyExists { name } => {
                write!(f, "profile '{name}' already exists")
            }
            ProfileError::Io(reason) => write!(f, "{reason}"),
        }
    }
}

impl std::error::Error for ProfileError {}

/// Windows reserved device names (C1.3): the grammar
/// admits these spellings, so they are refused
/// explicitly, case-insensitively.
const WINDOWS_RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Validate a profile name (assessment §2.2 + C1.3):
/// `^[a-z0-9][a-z0-9_-]{0,63}$`, and not a Windows
/// reserved device name. `default` is grammatically
/// valid; callers that operate on files refuse it
/// separately as [`ProfileError::ReservedName`].
pub fn validate_profile_name(name: &str) -> Result<(), ProfileError> {
    let invalid = |reason: &str| ProfileError::InvalidName {
        name: name.to_string(),
        reason: reason.to_string(),
    };
    if name.is_empty() {
        return Err(invalid("the name is empty"));
    }
    if name.len() > 64 {
        return Err(invalid("the name is longer than 64 characters"));
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap();
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return Err(invalid(
            "the name must start with a lowercase letter or a digit",
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err(invalid(
            "the name may only contain lowercase letters, digits, '-' and '_'",
        ));
    }
    if WINDOWS_RESERVED.contains(&name) {
        return Err(invalid("the name is a reserved device name on Windows"));
    }
    Ok(())
}

/// Whether `name` is grammatically usable at all
/// (enumeration filter).
pub fn name_is_valid(name: &str) -> bool {
    validate_profile_name(name).is_ok()
}

/// The path a profile name maps to under `dir`. The
/// caller is responsible for containment checks when
/// the path is actually used (see
/// [`resolve_profile_path`]).
pub fn profile_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.toml"))
}

/// Resolve a named profile's file with containment
/// (C1.3): the name is validated; when the file exists
/// (including as a symlink), its canonical path must
/// stay inside the canonical profiles directory.
pub fn resolve_profile_path(dir: &Path, name: &str) -> Result<PathBuf, ProfileError> {
    validate_profile_name(name)?;
    if name == DEFAULT_PROFILE {
        return Err(ProfileError::ReservedName);
    }
    let path = profile_path(dir, name);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ProfileError::NotFound {
                name: name.to_string(),
                path,
            })
        }
        Err(e) => return Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    };
    let _ = meta;
    let canonical_dir = std::fs::canonicalize(dir)
        .map_err(|e| ProfileError::Io(format!("profiles directory: {e}")))?;
    let canonical_file = std::fs::canonicalize(&path)
        .map_err(|e| ProfileError::Io(format!("profile '{name}': {e}")))?;
    if !canonical_file.starts_with(&canonical_dir) {
        return Err(ProfileError::Escapes {
            name: name.to_string(),
        });
    }
    Ok(path)
}

/// Parse and strictly validate profile text (D7).
/// Unknown keys, wrong types, an unrecognised
/// `context_policy`, and a `model` without a
/// `provider` (C1.1) are all malformed.
pub fn parse_profile(name: &str, text: &str) -> Result<Profile, ProfileError> {
    let malformed = |reason: String| ProfileError::Malformed {
        name: name.to_string(),
        reason,
    };
    let value: toml::Value = toml::from_str(text)
        .map_err(|e| malformed(format!("the file is not valid TOML: {e}")))?;
    let table = value
        .as_table()
        .ok_or_else(|| malformed("the file does not hold a TOML table".to_string()))?;
    const KEYS: [&str; 4] = ["provider", "model", "system_prompt_extra", "context_policy"];
    for key in table.keys() {
        if !KEYS.contains(&key.as_str()) {
            return Err(malformed(format!(
                "unknown key '{key}' — a profile may only set provider, model, system_prompt_extra and context_policy (credentials and endpoints belong to provider definitions, never to a profile)"
            )));
        }
    }
    let string_field = |key: &str| -> Result<Option<String>, ProfileError> {
        match table.get(key) {
            None => Ok(None),
            Some(v) => v
                .as_str()
                .map(|s| Some(s.to_string()))
                .ok_or_else(|| malformed(format!("'{key}' must be a string"))),
        }
    };
    let provider = string_field("provider")?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let model = string_field("model")?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if model.is_some() && provider.is_none() {
        return Err(malformed(
            "'model' requires an explicit 'provider' — a model is bound to the provider named in the same profile (C1.1)"
                .to_string(),
        ));
    }
    let context_policy = match string_field("context_policy")? {
        None => None,
        Some(raw) => match raw.trim() {
            "view" => Some(ContextPolicy::View),
            "folded" => Some(ContextPolicy::Folded),
            "full" => Some(ContextPolicy::Full),
            other => {
                return Err(malformed(format!(
                    "context_policy '{other}' is not one of \"view\", \"folded\", \"full\""
                )))
            }
        },
    };
    Ok(Profile {
        name: name.to_string(),
        provider,
        model,
        system_prompt_extra: string_field("system_prompt_extra")?,
        context_policy,
    })
}

/// Load a profile by name from `dir`. `default` yields
/// the built-in without touching the filesystem.
pub fn load_profile(dir: &Path, name: &str) -> Result<Profile, ProfileError> {
    validate_profile_name(name)?;
    if name == DEFAULT_PROFILE {
        return Ok(Profile::builtin_default());
    }
    let path = resolve_profile_path(dir, name)?;
    let text = std::fs::read_to_string(&path)
        .map_err(|e| ProfileError::Io(format!("profile '{name}': {e}")))?;
    parse_profile(name, &text)
}

/// One entry from enumerating the profiles directory.
#[derive(Debug, Clone, PartialEq)]
pub enum ProfileEntry {
    Builtin,
    Valid(Profile),
    Malformed { name: String, reason: String },
}

impl ProfileEntry {
    pub fn name(&self) -> &str {
        match self {
            ProfileEntry::Builtin => DEFAULT_PROFILE,
            ProfileEntry::Valid(p) => &p.name,
            ProfileEntry::Malformed { name, .. } => name,
        }
    }
}

/// Enumerate profiles: the built-in first, then every
/// grammatically named `*.toml` file in `dir`, sorted
/// by name. Malformed files are reported as malformed
/// entries, never silently omitted (D4). A missing
/// directory enumerates as just the built-in.
pub fn list_profiles(dir: &Path) -> Vec<ProfileEntry> {
    let mut out = vec![ProfileEntry::Builtin];
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("toml") {
                return None;
            }
            let stem = path.file_stem().and_then(|x| x.to_str())?.to_string();
            if name_is_valid(&stem) && stem != DEFAULT_PROFILE {
                Some(stem)
            } else {
                None
            }
        })
        .collect();
    names.sort();
    names.dedup();
    for name in names {
        match load_profile(dir, &name) {
            Ok(p) => out.push(ProfileEntry::Valid(p)),
            Err(ProfileError::Malformed { reason, .. }) => {
                out.push(ProfileEntry::Malformed { name, reason })
            }
            Err(ProfileError::Escapes { .. }) => out.push(ProfileEntry::Malformed {
                name,
                reason: "the file resolves outside the profiles directory".to_string(),
            }),
            Err(e) => out.push(ProfileEntry::Malformed {
                name,
                reason: e.to_string(),
            }),
        }
    }
    out
}

/// Render a profile canonically (creation and capture).
/// Fields are written in schema order; `None` fields
/// are omitted except where a caller renders a capture
/// (see [`render_capture`]).
pub fn render_profile(profile: &Profile, header_note: Option<&str>) -> String {
    let mut text = String::new();
    text.push_str(&format!("# gev profile \"{}\".\n", profile.name));
    text.push_str(
        "# Behavioral settings for this profile only: provider/model selection,\n\
         # the user system-prompt layer and the context policy. Provider\n\
         # definitions and credentials are shared and live elsewhere — a\n\
         # profile never holds a key. An omitted field does NOT fall back to\n\
         # ai.toml or remembered selections: it takes this profile's own\n\
         # default (first defined provider, that provider's own model, an\n\
         # empty prompt, the \"view\" context policy).\n",
    );
    if let Some(note) = header_note {
        for line in note.lines() {
            text.push_str(&format!("# {line}\n"));
        }
    }
    text.push('\n');
    text.push_str(&render_fields(profile, false));
    text
}

/// Render a captured profile (C1.2): every field is
/// written explicitly at its captured value, so the
/// snapshot cannot drift with its source.
pub fn render_capture(profile: &Profile, header_note: Option<&str>) -> String {
    let mut text = String::new();
    text.push_str(&format!("# gev profile \"{}\" — captured effective configuration.\n", profile.name));
    text.push_str(
        "# Every field is written explicitly: this file is a frozen snapshot\n\
         # and does not track later changes to ai.toml, remembered selections\n\
         # or any other profile.\n",
    );
    if let Some(note) = header_note {
        for line in note.lines() {
            text.push_str(&format!("# {line}\n"));
        }
    }
    text.push('\n');
    text.push_str(&render_fields(profile, true));
    text
}

fn render_fields(profile: &Profile, explicit: bool) -> String {
    let mut text = String::new();
    let basic = crate::statefile::basic_string;
    if explicit || profile.provider.is_some() {
        text.push_str(&format!(
            "provider = {}\n",
            basic(profile.provider.as_deref().unwrap_or_default())
        ));
    }
    if explicit || profile.model.is_some() {
        text.push_str(&format!(
            "model = {}\n",
            basic(profile.model.as_deref().unwrap_or_default())
        ));
    }
    if explicit || profile.system_prompt_extra.is_some() {
        text.push_str(&format!(
            "system_prompt_extra = {}\n",
            basic(profile.system_prompt_extra.as_deref().unwrap_or_default())
        ));
    }
    if explicit || profile.context_policy.is_some() {
        text.push_str(&format!(
            "context_policy = {}\n",
            basic(
                profile
                    .context_policy
                    .unwrap_or_default()
                    .as_str()
            )
        ));
    }
    text
}

/// The commented template a plain `create` writes: all
/// fields present but commented out, so a hand-authored
/// profile starts from the schema's own documentation.
pub fn profile_template(name: &str) -> String {
    format!(
        "# gev profile \"{name}\".\n\
         # Behavioral settings for this profile only. An omitted field does\n\
         # NOT fall back to ai.toml or remembered selections: it takes this\n\
         # profile's own default (first defined provider, that provider's\n\
         # own model, an empty prompt, the \"view\" context policy). A model\n\
         # requires an explicit provider in the same file. Credentials and\n\
         # endpoints never belong in a profile.\n\
         \n\
         # provider = \"OpenRouter\"\n\
         # model = \"\"\n\
         # system_prompt_extra = \"\"\n\
         # context_policy = \"view\"\n"
    )
}

/// Create a profile file with the given contents.
/// Never overwrites (the `create_new_file` discipline).
pub fn create_profile_file(dir: &Path, name: &str, contents: &str) -> Result<PathBuf, ProfileError> {
    validate_profile_name(name)?;
    if name == DEFAULT_PROFILE {
        return Err(ProfileError::ReservedName);
    }
    // Validate before writing: a created profile is
    // never born malformed.
    parse_profile(name, contents)?;
    std::fs::create_dir_all(dir)
        .map_err(|e| ProfileError::Io(format!("profiles directory: {e}")))?;
    let path = profile_path(dir, name);
    match persist::create_new_file(&path, contents.as_bytes()) {
        Ok(true) => Ok(path),
        Ok(false) => Err(ProfileError::AlreadyExists {
            name: name.to_string(),
        }),
        Err(e) => Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    }
}

/// Remove a profile file. Removing `default` is
/// refused; removing a missing profile is `NotFound`.
/// Assignments or sessions naming the removed profile
/// are NOT rewritten — they refuse at resolution (D4).
pub fn remove_profile(dir: &Path, name: &str) -> Result<(), ProfileError> {
    let path = resolve_profile_path(dir, name)?;
    std::fs::remove_file(&path)
        .map_err(|e| ProfileError::Io(format!("profile '{name}': {e}")))
}

/// Field-level changes to a profile file. `None` means
/// "leave the field"; `Some(None)` clears it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProfileChanges {
    pub provider: Option<Option<String>>,
    pub model: Option<Option<String>>,
    pub system_prompt_extra: Option<Option<String>>,
    pub context_policy: Option<Option<ContextPolicy>>,
}

/// Apply field changes to a profile file through the
/// locked atomic transaction machinery, with
/// span-scoped edits that preserve every other byte —
/// comments included. The result is re-validated
/// inside the transaction: a change that would make
/// the profile malformed (e.g. clearing the provider
/// while a model stands, C1.1) refuses and writes
/// nothing.
pub fn update_profile(
    dir: &Path,
    name: &str,
    changes: &ProfileChanges,
) -> Result<Profile, ProfileError> {
    let path = resolve_profile_path(dir, name)?;
    let changes = changes.clone();
    let name_owned = name.to_string();
    let outcome = persist::transact(
        &path,
        &TransactOpts::default(),
        |current: Option<&str>| -> Result<Option<String>, ProfileError> {
            let text = current.ok_or_else(|| ProfileError::NotFound {
                name: name_owned.clone(),
                path: path.clone(),
            })?;
            // The standing file must itself be valid
            // before it is edited.
            parse_profile(&name_owned, text)?;
            let edited = edit_profile_text(text, &changes);
            let parsed = parse_profile(&name_owned, &edited)?;
            let _ = parsed;
            Ok(Some(edited))
        },
    );
    match outcome {
        Ok(_) => load_profile(dir, name),
        Err(persist::PersistError::Aborted(e)) => Err(e),
        Err(e) => Err(ProfileError::Io(format!("profile '{name}': {e}"))),
    }
}

/// The span edit underneath [`update_profile`]: flat
/// top-level scalar replacement over a profile file.
/// A profile file has no tables (the schema forbids
/// them), so each field occupies one logical value
/// span: a single line, or a multi-line basic string
/// (`"""..."""`) for `system_prompt_extra`. Everything
/// outside the touched spans is preserved byte-for-byte.
pub fn edit_profile_text(text: &str, changes: &ProfileChanges) -> String {
    let mut out = text.to_string();
    let basic = crate::statefile::basic_string;
    let apply = |key: &str, change: &Option<Option<String>>, out: &mut String| {
        if let Some(value) = change {
            set_scalar_span(out, key, value.as_ref().map(|v| basic(v)));
        }
    };
    apply("provider", &changes.provider, &mut out);
    apply("model", &changes.model, &mut out);
    apply(
        "system_prompt_extra",
        &changes.system_prompt_extra,
        &mut out,
    );
    let policy_change = changes
        .context_policy
        .map(|v| v.map(|p| p.as_str().to_string()));
    apply("context_policy", &policy_change, &mut out);
    out
}

/// Set (or, with `None`, remove) one top-level scalar
/// in profile text, replacing its existing value span
/// or appending a new line at the end of the file.
fn set_scalar_span(text: &mut String, key: &str, rendered: Option<String>) {
    if let Some((start, end)) = scalar_span(text, key) {
        match rendered {
            Some(value) => {
                let line = format!("{key} = {value}");
                text.replace_range(start..end, &line);
            }
            None => {
                // Remove the whole span plus its line
                // ending, when one follows.
                let mut end = end;
                if text[end..].starts_with('\n') {
                    end += 1;
                }
                text.replace_range(start..end, "");
            }
        }
    } else if let Some(value) = rendered {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("{key} = {value}\n"));
    }
}

/// Locate one top-level `key = value` span (byte range
/// of the whole logical line(s), excluding the trailing
/// newline). Tracks multi-line basic strings so a
/// `"""` block belonging to another key is never
/// mistaken for content lines.
fn scalar_span(text: &str, key: &str) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    let mut in_multiline = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if in_multiline {
            if trimmed.contains("\"\"\"") {
                in_multiline = false;
            }
            offset += line.len();
            continue;
        }
        if trimmed.starts_with('#') || trimmed.is_empty() {
            offset += line.len();
            continue;
        }
        if trimmed.starts_with("\"\"\"") && trimmed.matches("\"\"\"").count() == 1 {
            in_multiline = true;
            offset += line.len();
            continue;
        }
        // A top-level assignment for our key?
        if let Some(eq) = trimmed.find('=') {
            let lhs = trimmed[..eq].trim();
            if lhs == key {
                let line_start = offset;
                let value_part = trimmed[eq + 1..].trim_start();
                if value_part.starts_with("\"\"\"") && value_part.matches("\"\"\"").count() == 1 {
                    // Multi-line value: the span runs to
                    // the line holding the closing quotes.
                    let mut end = offset + line.len();
                    let rest = &text[end..];
                    for extra in rest.split_inclusive('\n') {
                        end += extra.len();
                        if extra.contains("\"\"\"") {
                            break;
                        }
                    }
                    let end = end - usize::from(text[..end].ends_with('\n'));
                    return Some((line_start, end));
                }
                let end = offset + line.len() - usize::from(line.ends_with('\n'));
                return Some((line_start, end));
            }
            // Another key whose value is a multi-line
            // string: skip its body.
            let value_part = trimmed[eq + 1..].trim_start();
            if value_part.starts_with("\"\"\"") && value_part.matches("\"\"\"").count() == 1 {
                in_multiline = true;
            }
        }
        offset += line.len();
    }
    None
}

/// Record a provider/model selection INTO a named
/// profile (the profile-scoped write of §9.3): the
/// provider is set; an explicit model is set with it;
/// with no explicit model, the profile's model is
/// kept when the provider is unchanged and CLEARED
/// when the provider changes — a model is bound to
/// its provider (C1.1) and never carried across a
/// switch. Nothing outside the profile file is
/// written by this function.
pub fn record_selection(
    dir: &Path,
    name: &str,
    provider: &str,
    model: Option<&str>,
) -> Result<Profile, ProfileError> {
    let current = load_profile(dir, name)?;
    let provider_changed = current.provider.as_deref() != Some(provider);
    let changes = ProfileChanges {
        provider: Some(Some(provider.to_string())),
        model: match model {
            Some(m) => Some(Some(m.to_string())),
            None if provider_changed => Some(None),
            None => None,
        },
        ..ProfileChanges::default()
    };
    update_profile(dir, name, &changes)
}

/// This frontend's remembered assignment, when the
/// slice carries a usable one.
pub fn assignment(slice: &AiSlice, frontend: Frontend) -> Option<&str> {
    match frontend {
        Frontend::Cli => slice.profile_cli.as_deref(),
        Frontend::Editor => slice.profile_editor.as_deref(),
    }
}

/// The active profile name for one invocation, in the
/// §3.2 order: per-invocation selection, then the
/// remembered assignment, then the frontend default
/// (`default`).
pub fn active_profile_name(
    slice: &AiSlice,
    frontend: Frontend,
    invocation: Option<&str>,
) -> String {
    if let Some(name) = invocation.map(str::trim).filter(|s| !s.is_empty()) {
        return name.to_string();
    }
    if let Some(name) = assignment(slice, frontend) {
        return name.to_string();
    }
    DEFAULT_PROFILE.to_string()
}

/// Resolve the effective configuration under a
/// profile — the ONE profile-aware resolution entry
/// every host uses.
///
/// - `default`: the legacy walk, unchanged
///   ([`AiProviders::resolve_for_use`]).
/// - Named: the closed regime of §9.2. The result's
///   `profile_name` records the profile; a blocked or
///   rejected selected provider yields the blocked
///   stand-in (carrying the profile's own prompt layer
///   and policy); a profile naming an undefined
///   provider is an `Err` — never a fallthrough (D4).
pub fn resolve_profile_config(
    providers: &AiProviders,
    slice: &AiSlice,
    profile: &Profile,
) -> Result<AiConfig, String> {
    if profile.is_default() {
        let mut cfg = providers.resolve_for_use(slice);
        cfg.profile_name = DEFAULT_PROFILE.to_string();
        return Ok(cfg);
    }
    let merged = providers.merged_with_state(slice);
    let extra = profile.system_prompt_extra.as_deref().unwrap_or_default();
    let policy = profile.context_policy.unwrap_or_default();
    let name = match &profile.provider {
        Some(name) => name.clone(),
        None => merged
            .list
            .first()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "OpenRouter".to_string()),
    };
    if let Some(block) = merged
        .selection_blocks
        .iter()
        .find(|b| b.provider_name == name)
    {
        let mut cfg = crate::client::blocked_config(block, extra, policy);
        cfg.profile_name = profile.name.clone();
        return Ok(cfg);
    }
    let Some(provider) = merged.provider_named(&name) else {
        if let Some(rejection) = merged.auth_rejections.iter().find(|r| r.name == name) {
            let block = crate::client::SelectionBlock {
                provider_name: rejection.name.clone(),
                reason: rejection.reason.clone(),
            };
            let mut cfg = crate::client::blocked_config(&block, extra, policy);
            cfg.profile_name = profile.name.clone();
            return Ok(cfg);
        }
        return Err(format!(
            "profile '{}' names provider '{name}', which is not configured — see `gev model list`. Nothing was sent.",
            profile.name
        ));
    };
    // C1.1: the profile's model is bound to the
    // profile's provider. Validation guarantees a
    // model only stands beside its provider, and the
    // selected provider here IS the profile's provider
    // (or, with no provider field, no model can stand).
    let model_override = if profile.provider.as_deref() == Some(name.as_str()) {
        profile.model.as_deref()
    } else {
        None
    };
    let mut cfg = config_for(provider, model_override, extra, policy);
    cfg.profile_name = profile.name.clone();
    Ok(cfg)
}

/// Apply invocation-local `--provider`/`--model`
/// overrides over a profile-resolved config (C1.1).
/// An explicit `--model` always wins. A `--provider`
/// naming a DIFFERENT provider than the config's
/// resolves that provider with ITS OWN definition
/// default model under a named profile — the previous
/// provider's model (the profile's included) never
/// carries over. Under the default profile the legacy
/// A8f semantics apply (the caller uses
/// `crate::client`'s walk instead); this function is
/// the named-profile path.
pub fn apply_profile_overrides(
    providers: &AiProviders,
    slice: &AiSlice,
    profile: &Profile,
    base: &AiConfig,
    sel_provider: Option<&str>,
    sel_model: Option<&str>,
) -> Result<AiConfig, String> {
    let Some(name) = sel_provider else {
        let mut cfg = base.clone();
        if let Some(model) = sel_model {
            cfg.model = model.to_string();
        }
        return Ok(cfg);
    };
    if name == base.provider_name && base.selection_block.is_none() {
        let mut cfg = base.clone();
        if let Some(model) = sel_model {
            cfg.model = model.to_string();
        }
        return Ok(cfg);
    }
    let merged = providers.merged_with_state(slice);
    let extra = profile.system_prompt_extra.as_deref().unwrap_or_default();
    let policy = profile.context_policy.unwrap_or_default();
    if let Some(block) = merged
        .selection_blocks
        .iter()
        .find(|b| b.provider_name == name)
    {
        let mut cfg = crate::client::blocked_config(block, extra, policy);
        cfg.profile_name = profile.name.clone();
        return Ok(cfg);
    }
    let Some(provider) = merged.provider_named(name) else {
        if let Some(rejection) = merged.auth_rejections.iter().find(|r| r.name == name) {
            let block = crate::client::SelectionBlock {
                provider_name: rejection.name.clone(),
                reason: rejection.reason.clone(),
            };
            let mut cfg = crate::client::blocked_config(&block, extra, policy);
            cfg.profile_name = profile.name.clone();
            return Ok(cfg);
        }
        return Err(format!(
            "no provider named '{name}' is configured — see `gev model list`. Nothing was sent."
        ));
    };
    // No model_override from any remembered or profile
    // state: the definition default, or the explicit
    // invocation model — nothing else (C1.1).
    let mut cfg = config_for(provider, sel_model, extra, policy);
    cfg.profile_name = profile.name.clone();
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn providers() -> AiProviders {
        AiProviders::from_toml_str(
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://b/v1\"\nmodel = \"b-1\"\nauth = \"none\"\n",
        )
    }

    #[test]
    fn name_grammar_and_reserved() {
        assert!(validate_profile_name("research").is_ok());
        assert!(validate_profile_name("r-2_x").is_ok());
        assert!(validate_profile_name("").is_err());
        assert!(validate_profile_name("Research").is_err());
        assert!(validate_profile_name("../x").is_err());
        assert!(validate_profile_name("a/b").is_err());
        assert!(validate_profile_name("a b").is_err());
        assert!(validate_profile_name("-lead").is_err());
        assert!(validate_profile_name(&"a".repeat(65)).is_err());
        assert!(validate_profile_name("con").is_err());
        assert!(validate_profile_name("lpt1").is_err());
        assert!(validate_profile_name("com9").is_err());
        assert!(validate_profile_name("nul").is_err());
        assert!(validate_profile_name("console").is_ok());
    }

    #[test]
    fn parse_strictness() {
        let p = parse_profile("x", "provider = \"Alpha\"\n").unwrap();
        assert_eq!(p.provider.as_deref(), Some("Alpha"));
        // Unknown key (D7), incl. credential-shaped keys.
        assert!(parse_profile("x", "api_key = \"secret\"\n").is_err());
        assert!(parse_profile("x", "credential = \"c\"\n").is_err());
        assert!(parse_profile("x", "base_url = \"http://x\"\n").is_err());
        // Wrong type, bad policy, model without provider (C1.1).
        assert!(parse_profile("x", "provider = 3\n").is_err());
        assert!(parse_profile("x", "context_policy = \"sideways\"\n").is_err());
        assert!(parse_profile("x", "model = \"m\"\n").is_err());
        let p = parse_profile(
            "x",
            "provider = \"Alpha\"\nmodel = \"m\"\ncontext_policy = \"full\"\n",
        )
        .unwrap();
        assert_eq!(p.context_policy, Some(ContextPolicy::Full));
    }

    #[test]
    fn closed_regime_ignores_legacy_state() {
        let mut slice = AiSlice::default();
        slice.provider = Some("Beta".to_string());
        slice.set_model("Alpha", "legacy-override");
        let providers = providers();
        // Named profile naming Alpha: profile wins, and
        // the state model override for Alpha is NOT read.
        let profile = parse_profile("r", "provider = \"Alpha\"\n").unwrap();
        let cfg = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert_eq!(cfg.provider_name, "Alpha");
        assert_eq!(cfg.model, "a-1");
        assert_eq!(cfg.profile_name, "r");
        // Named profile with NO fields: intrinsic
        // defaults — first defined provider, its own
        // model, empty prompt, View — despite the state
        // pick naming Beta and ai.toml carrying layers
        // (none here, so prompt/policy defaults show).
        let empty = parse_profile("e", "").unwrap();
        let cfg = resolve_profile_config(&providers, &slice, &empty).unwrap();
        assert_eq!(cfg.provider_name, "Alpha");
        assert_eq!(cfg.model, "a-1");
        assert_eq!(cfg.system_prompt_extra, "");
        assert_eq!(cfg.context_policy, ContextPolicy::View);
        // The default profile keeps the legacy walk.
        let cfg = resolve_profile_config(&providers, &slice, &Profile::builtin_default()).unwrap();
        assert_eq!(cfg.provider_name, "Beta");
        assert_eq!(cfg.profile_name, "default");
    }

    #[test]
    fn closed_regime_unknown_provider_and_model_binding() {
        let slice = AiSlice::default();
        let providers = providers();
        let profile = parse_profile("r", "provider = \"Ghost\"\n").unwrap();
        assert!(resolve_profile_config(&providers, &slice, &profile).is_err());
        // C1.1: --provider switch does not carry the
        // profile's model.
        let profile =
            parse_profile("r", "provider = \"Alpha\"\nmodel = \"a-custom\"\n").unwrap();
        let base = resolve_profile_config(&providers, &slice, &profile).unwrap();
        assert_eq!(base.model, "a-custom");
        let switched =
            apply_profile_overrides(&providers, &slice, &profile, &base, Some("Beta"), None)
                .unwrap();
        assert_eq!(switched.provider_name, "Beta");
        assert_eq!(switched.model, "b-1");
        // Explicit --model still wins.
        let switched = apply_profile_overrides(
            &providers,
            &slice,
            &profile,
            &base,
            Some("Beta"),
            Some("explicit-1"),
        )
        .unwrap();
        assert_eq!(switched.model, "explicit-1");
    }

    #[test]
    fn edit_preserves_comments_and_other_fields() {
        let text = "# my note\nprovider = \"Alpha\" # keep me\n# another\ncontext_policy = \"view\"\n";
        let changes = ProfileChanges {
            provider: Some(Some("Beta".to_string())),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(text, &changes);
        assert!(out.contains("# my note"), "{out}");
        assert!(out.contains("# another"), "{out}");
        // The provider line is replaced (its trailing
        // comment belongs to the replaced span's line in
        // this writer's rule: the whole line is the span).
        assert!(out.contains("provider = \"Beta\""), "{out}");
        assert!(out.contains("context_policy = \"view\""), "{out}");
        // Clearing removes the line; appending adds one.
        let changes = ProfileChanges {
            context_policy: Some(None),
            system_prompt_extra: Some(Some("be terse".to_string())),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(&out, &changes);
        assert!(!out.contains("context_policy"), "{out}");
        assert!(out.contains("system_prompt_extra = \"be terse\""), "{out}");
    }

    #[test]
    fn edit_multiline_prompt_span() {
        let text = "provider = \"Alpha\"\nsystem_prompt_extra = \"\"\"\nline one\nline two\n\"\"\"\ncontext_policy = \"full\"\n";
        let changes = ProfileChanges {
            system_prompt_extra: Some(Some("short".to_string())),
            ..ProfileChanges::default()
        };
        let out = edit_profile_text(text, &changes);
        assert!(out.contains("system_prompt_extra = \"short\""), "{out}");
        assert!(!out.contains("line one"), "{out}");
        assert!(out.contains("context_policy = \"full\""), "{out}");
        let parsed = parse_profile("x", &out).unwrap();
        assert_eq!(parsed.system_prompt_extra.as_deref(), Some("short"));
    }

    #[test]
    fn create_list_remove_round_trip() {
        let dir = std::env::temp_dir().join(format!("gev-c1-profile-{}", std::process::id()));
        let pdir = dir.join("profiles");
        std::fs::create_dir_all(&pdir).unwrap();
        let profile = Profile {
            name: "research".to_string(),
            provider: Some("Alpha".to_string()),
            ..Profile::default()
        };
        create_profile_file(&pdir, "research", &render_profile(&profile, None)).unwrap();
        assert!(matches!(
            create_profile_file(&pdir, "research", &render_profile(&profile, None)),
            Err(ProfileError::AlreadyExists { .. })
        ));
        let loaded = load_profile(&pdir, "research").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Alpha"));
        // Malformed neighbour is listed, not hidden.
        std::fs::write(pdir.join("broken.toml"), "nope = 1\n").unwrap();
        let entries = list_profiles(&pdir);
        assert!(matches!(entries[0], ProfileEntry::Builtin));
        assert!(entries
            .iter()
            .any(|e| matches!(e, ProfileEntry::Malformed { name, .. } if name == "broken")));
        remove_profile(&pdir, "research").unwrap();
        assert!(matches!(
            load_profile(&pdir, "research"),
            Err(ProfileError::NotFound { .. })
        ));
        assert!(matches!(
            remove_profile(&pdir, "default"),
            Err(ProfileError::ReservedName)
        ));
        std::fs::remove_dir_all(&dir).ok();
    }
}

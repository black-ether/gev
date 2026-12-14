//! The AI slice of the persisted state: the AI
//! panel's remembered choices — the active
//! provider pick, per-provider model overrides,
//! panel-added provider definitions that live in
//! `state.toml` instead of `ai.toml`, and the
//! selection blocks provider removals record.
//!
//! This module is one of the state file's two
//! logical owners (A7b): it owns exactly the four
//! AI keys (`ai_provider`, `ai_models`,
//! `ai_providers`, `ai_blocked`). The viewer keys
//! (`preset`, `compact`, `comments`) belong to
//! the host crate's state module. Both owners
//! write through the one shared transaction
//! machinery in [`crate::statefile`] — the same
//! lock, the same corruption recovery, the same
//! unknown-field preservation — and each owner's
//! op type names only its own keys, so a write
//! through one owner cannot touch the other
//! owner's fields. At A7d this owner moved into
//! gev-ai with the machinery; its parse and
//! render are its own now (the per-owner
//! separation plan §3.4 assigned to this move):
//! the viewer keys are preserved unknowns to
//! this owner, carried through its rewrites
//! verbatim, in their canonical positions.
//! Only NAMES live here — provider names, model
//! ids, and the NAMES of key environment
//! variables; a key itself is never state.

use std::path::{Path, PathBuf};

use crate::client::{interpret_auth, AuthMethod, Provider, SelectionBlock};
use crate::persist::TransactOpts;
use crate::statefile::{self, OpApply, ParsedFile, StateContents};

pub use crate::statefile::{StateCommit, StateError, StateTxError};

/// The AI owner's committed transaction: the
/// shared commit shape over this owner's slice.
pub type AiCommit = StateCommit<AiSlice>;

/// A provider the user added from the AI panel that
/// could not be appended to `ai.toml` (or has not been
/// yet): the same fields an `ai.toml` `[[providers]]`
/// entry carries — the four originals plus, since
/// A6d, the authentication method and the credential
/// reference, so a fallback definition is the same
/// definition whichever file holds it. References
/// and env names only: a key itself is never state.
#[derive(Debug, Clone, Default)]
pub struct AddedProvider {
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub api_key_env: String,
    pub auth: AuthMethod,
    pub credential: String,
    /// Keys inside this entry that the state layer
    /// does not know (A6g step 0): hand-added or
    /// future fields, carried as parsed values so a
    /// state rewrite re-renders them semantically
    /// instead of dropping them (the gap A6f-1
    /// recorded). Preservation cargo only — never
    /// interpreted, and deliberately NOT part of
    /// the entry's identity: equality (below) and
    /// every management decision compare the six
    /// definition fields alone, exactly as before
    /// this field existed.
    pub unknown: Vec<(String, toml::Value)>,
}

impl PartialEq for AddedProvider {
    /// Definition identity: the six known fields.
    /// The preserved unknowns ride along on
    /// whichever side a transaction carries; they
    /// are not a difference a state op is emitted
    /// for (no panel or management flow edits
    /// them), so they stay out of the comparison —
    /// the same stance `PersistedState`'s derived
    /// equality takes toward unknown TOP-LEVEL
    /// keys, which live outside the state entirely.
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.base_url == other.base_url
            && self.model == other.model
            && self.api_key_env == other.api_key_env
            && self.auth == other.auth
            && self.credential == other.credential
    }
}

impl Eq for AddedProvider {}

/// The engine's provider definition for a
/// state-held fallback: the one conversion every
/// host used to hand-write (six fields, verbatim)
/// before the A7e assembly consolidation. The
/// preserved unknowns are NOT carried — they are
/// preservation cargo for the state file, never
/// part of a definition the engine resolves.
impl From<&AddedProvider> for Provider {
    fn from(added: &AddedProvider) -> Provider {
        Provider {
            name: added.name.clone(),
            base_url: added.base_url.clone(),
            model: added.model.clone(),
            api_key_env: added.api_key_env.clone(),
            auth: added.auth,
            credential: added.credential.clone(),
        }
    }
}

/// The engine's selection block for a state-held
/// block record: the second hand-written mapping
/// the A7e consolidation retires. Name and reason,
/// verbatim.
impl From<&BlockedSelection> for SelectionBlock {
    fn from(blocked: &BlockedSelection) -> SelectionBlock {
        SelectionBlock {
            provider_name: blocked.name.clone(),
            reason: blocked.reason.clone(),
        }
    }
}

/// A provider name under a selection block
/// (A6f-3, carried requirement 4): a removal
/// promoted a shadowed definition — or restored
/// the built-in default — under a name that was
/// the selected provider, so the name's sends
/// stay blocked (the engine's `selection_block`
/// refusal) until the user explicitly selects a
/// provider. The record is management-owned
/// selection state: it is written and cleared by
/// the provider-management layer's rules (see
/// `crate::manage`), never by the panel, and it
/// carries the reason the block was set so the
/// refusal can say why. Names only, plus the
/// reason — never a key.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlockedSelection {
    pub name: String,
    pub reason: String,
}

/// The AI slice of the state file: the active provider
/// name, per-provider model overrides (provider name →
/// model id), and any panel-added providers stored here
/// instead of `ai.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AiSlice {
    pub provider: Option<String>,
    pub models: Vec<(String, String)>,
    pub providers: Vec<AddedProvider>,
    /// Selection blocks set by provider removals
    /// (A6f-3): see [`BlockedSelection`].
    pub blocked: Vec<BlockedSelection>,
    /// The CLI frontend's remembered profile
    /// assignment (C1, D2): a profile NAME only.
    pub profile_cli: Option<String>,
    /// The editor frontend's remembered profile
    /// assignment (C1, D2): a profile NAME only.
    pub profile_editor: Option<String>,
}

impl AiSlice {
    /// Nothing remembered: the writer then emits
    /// exactly the pre-AI three-line state file.
    pub fn is_empty(&self) -> bool {
        self.provider.is_none()
            && self.models.is_empty()
            && self.providers.is_empty()
            && self.blocked.is_empty()
            && self.profile_cli.is_none()
            && self.profile_editor.is_none()
    }

    /// The remembered model override for a provider.
    pub fn model_for(&self, provider: &str) -> Option<&str> {
        self.models
            .iter()
            .find(|(name, _)| name == provider)
            .map(|(_, model)| model.as_str())
    }

    /// Set (or replace) a provider's model override.
    pub fn set_model(&mut self, provider: &str, model: &str) {
        if let Some(entry) = self.models.iter_mut().find(|(name, _)| name == provider) {
            entry.1 = model.to_string();
        } else {
            self.models.push((provider.to_string(), model.to_string()));
        }
    }
}

/// Load the AI slice from its default location
/// (the state file beside the theme file). No
/// resolvable home, no file, or an
/// unreadable/corrupt file all yield the empty
/// slice — absence is the ordinary case, never
/// an error.
pub fn load() -> AiSlice {
    match path() {
        Some(path) => load_from_path(&path),
        None => AiSlice::default(),
    }
}

/// Load the AI slice from an explicit state-file
/// path (the injectable core the tests use, so
/// no test ever touches the real `$HOME`).
pub fn load_from_path(path: &Path) -> AiSlice {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_ai(&text),
        Err(_) => AiSlice::default(),
    }
}

/// Load the AI slice from an explicit state-file
/// path, CHECKED (A8b): the public form of the
/// checked-read discipline the editor's panel
/// applies at reconcile (its `read_ai_slice_checked`,
/// A7f.2 S3), so every host — editor and CLI alike —
/// shares one definition of "read reliably". The
/// taxonomy: the file is absent (the empty slice is
/// the truth), or it reads as UTF-8 and parses as a
/// TOML document (the per-field tolerance inside a
/// parseable document is the established discipline,
/// the same one the transaction machinery's parse
/// applies). An I/O failure, invalid UTF-8, or a
/// document that does not parse at all is
/// unreliable — `Err` carries the reason — because
/// the slice's security-relevant contents
/// (definitions, removal blocks) cannot be known,
/// and a host must refuse rather than resolve over
/// stale security state. The tolerant
/// [`load_from_path`] remains for hosts whose
/// contract is absence-as-truth.
pub fn load_from_path_checked(path: &Path) -> Result<AiSlice, String> {
    use std::io::ErrorKind;
    match std::fs::read_to_string(path) {
        Ok(text) => {
            if text.trim().is_empty() {
                return Ok(AiSlice::default());
            }
            if toml::from_str::<toml::Value>(&text).is_err() {
                return Err("the file is not valid TOML".to_string());
            }
            Ok(parse_ai(&text))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(AiSlice::default()),
        Err(e) => Err(format!("{e}")),
    }
}

/// Parse the AI slice out of state text. Never
/// panics: any content yields some `AiSlice`
/// (a document that does not parse as TOML at
/// all yields the empty slice).
pub fn parse_ai(text: &str) -> AiSlice {
    match toml::from_str::<toml::Value>(text) {
        Ok(doc) => parse_ai_value(&doc),
        Err(_) => AiSlice::default(),
    }
}

/// The AI slice of a parsed state document: the
/// per-field tolerant read of the four AI keys
/// (a field that is missing or wrong-typed is
/// ignored while its valid siblings still apply).
/// Public because the host's whole-file state
/// load composes this owner's read over the
/// document it parsed (A7d).
pub fn parse_ai_value(doc: &toml::Value) -> AiSlice {
    let name_field = |key: &str| {
        doc.get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    AiSlice {
        provider: name_field("ai_provider"),
        models: parse_ai_models(doc.get("ai_models")),
        providers: parse_ai_providers(doc.get("ai_providers")),
        blocked: parse_ai_blocked(doc.get("ai_blocked")),
        profile_cli: name_field("profile_cli"),
        profile_editor: name_field("profile_editor"),
    }
}

/// The `[[ai_blocked]]` array (A6f-3): selection
/// blocks recorded by provider removals. Entries
/// with a usable name only; the reason rides
/// verbatim (it is the refusal's wording). This
/// file's tolerant discipline applies as
/// elsewhere: a malformed entry is dropped, its
/// siblings still apply.
fn parse_ai_blocked(value: Option<&toml::Value>) -> Vec<BlockedSelection> {
    let Some(entries) = value.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let table = entry.as_table()?;
            let name = table
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let reason = table
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            Some(BlockedSelection { name, reason })
        })
        .collect()
}

/// The `[ai_models]` table: string → string entries
/// only, sorted by provider name so the in-memory
/// shape is canonical (the writer sorts identically,
/// which keeps write-then-compare stable).
fn parse_ai_models(value: Option<&toml::Value>) -> Vec<(String, String)> {
    let Some(table) = value.and_then(|v| v.as_table()) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = table
        .iter()
        .filter_map(|(name, model)| {
            model
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(|m| (name.clone(), m.to_string()))
        })
        .collect();
    out.sort();
    out
}

/// The `[[ai_providers]]` array: entries with a usable
/// name and endpoint only; the other fields default to
/// empty (unchosen model, keyless). The authentication
/// fields are interpreted by the engine's one
/// implementation (`interpret_auth`, A6d): an entry
/// whose explicit auth shape is invalid is dropped —
/// this file's established discipline for unusable
/// entries, and the strict posture (a stored entry
/// without its credential reference is never carried
/// as keyless). Entries written before A6d carry no
/// auth fields and derive exactly as they always did.
fn parse_ai_providers(value: Option<&toml::Value>) -> Vec<AddedProvider> {
    let Some(entries) = value.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let table = entry.as_table()?;
            let field = |key: &str| {
                table
                    .get(key)
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_string()
            };
            let opt_field = |key: &str| {
                table
                    .get(key)
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            };
            let name = field("name");
            let base_url = field("base_url");
            if name.is_empty() || base_url.is_empty() {
                return None;
            }
            let api_key_env = field("api_key_env");
            let (auth, credential) =
                interpret_auth(opt_field("auth"), &api_key_env, opt_field("credential")).ok()?;
            // Keys beyond the six known ones are
            // preservation cargo (A6g step 0): kept
            // as parsed values so the renderer can
            // re-emit them semantically (see
            // `AddedProvider::unknown`).
            const KNOWN_ENTRY_KEYS: [&str; 6] =
                ["name", "base_url", "model", "api_key_env", "auth", "credential"];
            let unknown: Vec<(String, toml::Value)> = table
                .iter()
                .filter(|(key, _)| !KNOWN_ENTRY_KEYS.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            Some(AddedProvider {
                name,
                base_url,
                model: field("model"),
                api_key_env,
                auth,
                credential,
                unknown,
            })
        })
        .collect()
}

/// One field-level change to the AI slice: the
/// unit an AI-owner state transaction applies to
/// the freshly re-read contents. These are the
/// only ops the AI owner can emit — the viewer
/// keys are not nameable here (A7b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiStateOp {
    /// Set (or, with `None`, clear) the remembered
    /// active AI provider.
    SetAiProvider(Option<String>),
    /// Set one provider's remembered model override.
    SetAiModel {
        provider: String,
        model: String,
    },
    /// Drop one provider's remembered model override
    /// (A6f-2: the selection cleanup a provider
    /// removal performs, and the source half of a
    /// rename's override migration). Dropping an
    /// override that does not exist is a no-op.
    RemoveAiModel { provider: String },
    /// Replace the panel-added provider list (the
    /// `[[ai_providers]]` fallback definitions).
    SetAiProviders(Vec<AddedProvider>),
    /// Replace the selection-block list (the
    /// `[[ai_blocked]]` records, A6f-3). A
    /// selection-class write, not a definition:
    /// it changes what a *name* may send to,
    /// never what a provider is.
    SetAiBlocked(Vec<BlockedSelection>),
    /// Set (or, with `None`, clear) one frontend's
    /// remembered profile assignment (C1, D2). A
    /// routing record, not a behavioral selection:
    /// it names which profile a frontend resolves
    /// under, and changes no existing session's
    /// binding.
    SetProfileAssignment {
        frontend: crate::profile::Frontend,
        name: Option<String>,
    },
}

impl AiStateOp {
    fn apply(&self, ai: &mut AiSlice) {
        match self {
            AiStateOp::SetAiProvider(provider) => ai.provider = provider.clone(),
            AiStateOp::SetAiModel { provider, model } => ai.set_model(provider, model),
            AiStateOp::RemoveAiModel { provider } => {
                ai.models.retain(|(name, _)| name != provider)
            }
            AiStateOp::SetAiProviders(providers) => ai.providers = providers.clone(),
            AiStateOp::SetAiBlocked(blocked) => ai.blocked = blocked.clone(),
            AiStateOp::SetProfileAssignment { frontend, name } => match frontend {
                crate::profile::Frontend::Cli => ai.profile_cli = name.clone(),
                crate::profile::Frontend::Editor => ai.profile_editor = name.clone(),
            },
        }
    }

    /// Whether this op carries a provider
    /// *definition* — the strict persistence class
    /// (amendment 3). The fallback list is the only
    /// state write that defines a provider (name,
    /// endpoint, key environment); the active
    /// provider pick and the model overrides are
    /// selections over definitions and belong to
    /// the preference class.
    pub fn is_definition(&self) -> bool {
        matches!(self, AiStateOp::SetAiProviders(_))
    }
}

impl OpApply<AiSlice> for AiStateOp {
    fn apply(&self, state: &mut AiSlice) {
        self.apply(state);
    }
}

/// Serialize one table-class unknown key of an
/// `[[ai_providers]]` entry as a fragment rooted at
/// a synthetic `ai_providers` table, so the
/// serializer emits the `[ai_providers.<key>]` (or
/// `[[ai_providers.<key>]]`) headers that attach the
/// value to the most recent entry. Like
/// [`statefile::render_fragment`], a pathological
/// value degrades to dropping this key rather than
/// failing the whole write.
fn render_entry_table_fragment(key: &str, value: &toml::Value) -> String {
    let mut entry_map = toml::map::Map::new();
    entry_map.insert(key.to_string(), value.clone());
    let mut root = toml::map::Map::new();
    root.insert(
        "ai_providers".to_string(),
        toml::Value::Table(entry_map),
    );
    toml::to_string(&toml::Value::Table(root)).unwrap_or_default()
}

impl StateContents for AiSlice {
    const KNOWN_KEYS: &'static [&'static str] = &[
        "ai_provider",
        "ai_models",
        "ai_providers",
        "ai_blocked",
        "profile_cli",
        "profile_editor",
    ];

    fn parse_doc(doc: &toml::Value) -> Self {
        parse_ai_value(doc)
    }

    /// Render the file from the AI owner's view:
    /// the preserved viewer scalars first, in
    /// their canonical order, then this slice's
    /// own sections — the historical writer's
    /// byte layout, produced from this owner's
    /// side of the split (A7d). Fields the slice
    /// does not state are omitted — a transaction
    /// never invents values for fields its ops
    /// did not touch.
    fn render(&self, file: &ParsedFile<Self>) -> String {
        let ai = self;
        let mut text = String::new();
        // The viewer owner's scalars, preserved:
        // carried verbatim, in canonical position
        // at the head of the file.
        for key in ["preset", "compact", "comments"] {
            if let Some(value) = file.unknown_scalar(key) {
                text.push_str(&statefile::render_entry(key, value));
            }
        }
        if let Some(provider) = &ai.provider {
            text.push_str(&format!(
                "ai_provider = {}\n",
                statefile::basic_string(provider)
            ));
        }
        if let Some(name) = &ai.profile_cli {
            text.push_str(&format!(
                "profile_cli = {}\n",
                statefile::basic_string(name)
            ));
        }
        if let Some(name) = &ai.profile_editor {
            text.push_str(&format!(
                "profile_editor = {}\n",
                statefile::basic_string(name)
            ));
        }
        text.push_str(&statefile::render_fragment(
            &file.unknown_scalars_except(&["preset", "compact", "comments"]),
        ));
        if !ai.models.is_empty() {
            let mut models = ai.models.clone();
            models.sort();
            text.push_str("\n[ai_models]\n");
            for (name, model) in models {
                text.push_str(&format!(
                    "{} = {}\n",
                    statefile::basic_string(&name),
                    statefile::basic_string(&model)
                ));
            }
        }
        for provider in &ai.providers {
            // The auth lines follow the append block's
            // rule (A6d): present only where the legacy
            // derivation from `api_key_env` would lose
            // them, so an ordinary env or keyless entry
            // keeps the exact bytes it has always had,
            // and a stored entry carries both lines.
            let mut auth_lines = String::new();
            if provider.auth != AuthMethod::derive(&provider.api_key_env) {
                auth_lines.push_str(&format!(
                    "auth = {}\n",
                    statefile::basic_string(provider.auth.as_str())
                ));
            }
            if !provider.credential.is_empty() {
                auth_lines.push_str(&format!(
                    "credential = {}\n",
                    statefile::basic_string(&provider.credential)
                ));
            }
            text.push_str(&format!(
                "\n[[ai_providers]]\nname = {}\nbase_url = {}\napi_key_env = {}\n{}model = {}\n",
                statefile::basic_string(&provider.name),
                statefile::basic_string(&provider.base_url),
                statefile::basic_string(&provider.api_key_env),
                auth_lines,
                statefile::basic_string(&provider.model),
            ));
            // The entry's preserved unknown keys (A6g
            // step 0), re-rendered semantically: values
            // that can stand on a `key = value` line go
            // inside the entry's block; table-class
            // values (tables, arrays of tables) go after
            // it as `[ai_providers.<key>]` fragments —
            // a dotted header there attaches to the
            // array's most recent element, which is
            // this entry, provided it is emitted before
            // the next `[[ai_providers]]` header (the
            // loop's order guarantees that). Formatting
            // is the serializer's, not the source's:
            // semantic preservation, not byte-exactness.
            // Two passes, not source order: every inline
            // value must precede the first table header,
            // or it would land inside that subtable.
            for (key, value) in &provider.unknown {
                if !statefile::is_table_class(value) {
                    let entry = (key.clone(), value.clone());
                    text.push_str(&statefile::render_fragment(std::slice::from_ref(&entry)));
                }
            }
            for (key, value) in &provider.unknown {
                if statefile::is_table_class(value) {
                    text.push_str(&render_entry_table_fragment(key, value));
                }
            }
        }
        for blocked in &ai.blocked {
            text.push_str(&format!(
                "\n[[ai_blocked]]\nname = {}\nreason = {}\n",
                statefile::basic_string(&blocked.name),
                statefile::basic_string(&blocked.reason),
            ));
        }
        for entry in &file.unknown_tables {
            text.push('\n');
            text.push_str(&statefile::render_fragment(std::slice::from_ref(entry)));
        }
        text
    }
}

/// Run one AI-owner state transaction: apply
/// `ops`, in order, to the state file at `path`
/// through the shared transaction machinery
/// ([`crate::statefile`]) — the same lock,
/// fresh-read, corruption recovery and
/// unknown-field preservation the viewer owner
/// writes through; the ops name AI keys only,
/// so the viewer keys and every unknown field
/// are carried through untouched.
pub fn transact_state(
    path: &Path,
    opts: &TransactOpts,
    ops: &[AiStateOp],
) -> Result<AiCommit, StateError> {
    statefile::transact_ops(path, opts, ops)
}

/// Run one AI-owner state transaction whose ops
/// are *computed from the freshly re-read AI
/// slice, inside the lock* (A6f-2): the
/// computation receives the fresh [`AiSlice`] —
/// the same contents the returned ops then apply
/// to — so a caller can validate against the AI
/// state as it stands at the decision point (the
/// provider-management layer's
/// validation-inside-the-transaction rule) and
/// refuse with its own typed reason, which
/// rides back as [`StateTxError::Aborted`] with
/// nothing written. Everything else is
/// [`transact_state`]'s machinery, shared. The
/// computation also returns a value (facts
/// gathered from the fresh slice), which rides
/// back beside the commit.
pub fn transact_state_with<T, E>(
    path: &Path,
    opts: &TransactOpts,
    compute: impl FnOnce(&AiSlice) -> Result<(Vec<AiStateOp>, T), E>,
) -> Result<(AiCommit, T), StateTxError<E>> {
    statefile::transact(path, opts, compute)
}

/// The state file's path (the engine's shared
/// resolution in [`crate::paths`] — one file,
/// one path, the same home chain the host's
/// viewer owner resolves through).
pub fn path() -> Option<PathBuf> {
    crate::paths::state_path_with(&|name| std::env::var_os(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a8b_checked_load_distinguishes_absent_valid_and_unreliable() {
        // The A8b public checked loader's taxonomy,
        // pinned at the surface the CLI consumes:
        // absent = the empty slice is the truth; a
        // parseable document = its tolerant slice;
        // a document that does not parse at all =
        // unreliable, with a reason.
        let (dir, path) = temp_state_dir("a8b-checked-load");
        assert_eq!(load_from_path_checked(&path).unwrap(), AiSlice::default());
        std::fs::write(&path, "ai_provider = \"Local\"\n").unwrap();
        let slice = load_from_path_checked(&path).unwrap();
        assert_eq!(slice.provider.as_deref(), Some("Local"));
        std::fs::write(&path, "this is = = not toml").unwrap();
        let err = load_from_path_checked(&path).unwrap_err();
        assert!(err.contains("not valid TOML"), "the reason names the class: {err}");
        std::fs::write(&path, "").unwrap();
        assert_eq!(load_from_path_checked(&path).unwrap(), AiSlice::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a7b_ai_owner_writes_preserve_the_viewer_triple_and_unknowns() {
        // The A7b split's cross-preservation bar,
        // AI → viewer direction (the mirror of the
        // state suite's viewer → AI pins): a
        // transaction through THIS owner — AI ops
        // only — lands its own keys and carries the
        // viewer triple and every unknown field
        // through untouched.
        let (dir, path) = temp_state_dir("a7b-ai-owner");
        std::fs::write(
            &path,
            "preset = \"Matrix\"\ncompact = true\ncomments = false\nfuture_note = \"keep me\"\n\n[future_table]\nlevel = 3\n",
        )
        .unwrap();
        transact_state(
            &path,
            &TransactOpts::default(),
            &[
                AiStateOp::SetAiProvider(Some("Local".to_string())),
                AiStateOp::SetAiModel {
                    provider: "Local".to_string(),
                    model: "llama3.2".to_string(),
                },
            ],
        )
        .unwrap();
        // The viewer triple survives semantically…
        // (read back as the preserved values they
        // are to this owner — the viewer owner's
        // own typed read-back lives in the host
        // crate, whose cross-owner pins cover the
        // pair; A7d.)
        let text = std::fs::read_to_string(&path).unwrap();
        let value: toml::Value = toml::from_str(&text).unwrap();
        {
            let table = value.as_table().unwrap();
            assert_eq!(table["preset"], toml::Value::String("Matrix".into()));
            assert_eq!(table["compact"], toml::Value::Boolean(true));
            assert_eq!(table["comments"], toml::Value::Boolean(false));
        }
        // …the AI writes landed…
        let back = load_from_path(&path);
        assert_eq!(back.provider.as_deref(), Some("Local"));
        assert_eq!(back.model_for("Local"), Some("llama3.2"));
        // …the unknowns survive semantically…
        let table = value.as_table().unwrap();
        assert_eq!(table["future_note"], toml::Value::String("keep me".into()));
        assert_eq!(table["future_table"]["level"], toml::Value::Integer(3));
        // …and the viewer lines keep their canonical
        // bytes at the head of the file.
        assert!(
            text.starts_with("preset = \"Matrix\"\ncompact = true\ncomments = false\n"),
            "{text}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    fn temp_state_dir(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("gev-aistate-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.toml");
        (dir, path)
    }

    // The two-process harness (mirrors the state
    // suite's): this test binary re-executed with
    // `--exact`, an env var selecting the child
    // role, a file start gate instead of timing.

    const CHILD_ENV: &str = "GEV_STATE_CHILD";
    const CHILD_DIR_ENV: &str = "GEV_STATE_CHILD_DIR";

    fn child_spec(test: &str) -> Option<(String, std::path::PathBuf)> {
        let spec = std::env::var(CHILD_ENV).ok()?;
        let (name, role) = spec.split_once(':')?;
        if name != test {
            return None;
        }
        let dir = std::env::var(CHILD_DIR_ENV).ok()?;
        Some((role.to_string(), std::path::PathBuf::from(dir)))
    }

    #[test]
    fn a6f3_blocked_records_parse_render_and_round_trip() {
        // Parse: the [[ai_blocked]] records read
        // tolerantly (a nameless entry drops, its
        // sibling stands).
        let slice = parse_ai(
            "[[ai_blocked]]\nname = \"Twin\"\nreason = \"removed; a twin stands in\"\n\n[[ai_blocked]]\nreason = \"no name\"\n",
        );
        assert_eq!(
            slice.blocked,
            vec![BlockedSelection {
                name: "Twin".to_string(),
                reason: "removed; a twin stands in".to_string(),
            }]
        );
        // Render + reparse: a transaction carrying
        // the op writes the section, and the file
        // loads back to the same slice. With no
        // records, the section is absent entirely
        // (the pre-A6f-3 bytes are unchanged).
        let dir = std::env::temp_dir().join(format!("gev-state-blocked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.toml");
        let opts = TransactOpts::new(std::time::Duration::from_secs(2));
        transact_state(
            &path,
            &opts,
            &[AiStateOp::SetAiBlocked(vec![BlockedSelection {
                name: "Twin".to_string(),
                reason: "removed".to_string(),
            }])],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("[[ai_blocked]]\nname = \"Twin\"\nreason = \"removed\"\n"),
            "{text}"
        );
        assert_eq!(load_from_path(&path).blocked.len(), 1);
        transact_state(&path, &opts, &[AiStateOp::SetAiBlocked(Vec::new())]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("ai_blocked"), "{text}");
        assert!(load_from_path(&path).blocked.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }


    #[test]
    fn two_processes_disjoint_ai_slice_updates_both_survive() {
        const TEST: &str = "two_processes_disjoint_ai_slice_updates_both_survive";
        if let Some((role, dir)) = child_spec(TEST) {
            let path = dir.join("state.toml");
            // Wait for the start gate.
            let gate = dir.join("go");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
            while !gate.exists() {
                assert!(std::time::Instant::now() < deadline, "gate never opened");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let opts = TransactOpts::new(std::time::Duration::from_secs(30));
            for i in 1..=10 {
                let op = if role == "model" {
                    AiStateOp::SetAiModel {
                        provider: "P".to_string(),
                        model: format!("m{i}"),
                    }
                } else {
                    AiStateOp::SetAiProvider(Some(format!("prov{i}")))
                };
                match transact_state(&path, &opts, &[op]) {
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("child {role} transaction {i} failed: {e}");
                        std::process::exit(3);
                    }
                }
            }
            std::process::exit(0);
        }
        let (dir, path) = temp_state_dir("twoproc");
        // Seed: an existing file carrying only the
        // viewer triple (written here as bytes; the
        // children exercise the AI owner alone).
        std::fs::write(&path, "preset = \"Default\"\ncompact = false\ncomments = false\n").unwrap();
        let spawn = |role: &str| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "aistate::tests::two_processes_disjoint_ai_slice_updates_both_survive",
                    "--test-threads=1",
                ])
                .env(CHILD_ENV, format!("{TEST}:{role}"))
                .env(CHILD_DIR_ENV, &dir)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        };
        let model_child = spawn("model");
        let provider_child = spawn("provider");
        std::fs::write(dir.join("go"), "").unwrap();
        for (child, role) in [(model_child, "model"), (provider_child, "provider")] {
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "child {role} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let back = load_from_path(&path);
        assert_eq!(
            back.model_for("P"),
            Some("m10"),
            "the model writer's final override survives"
        );
        assert_eq!(
            back.provider.as_deref(),
            Some("prov10"),
            "the provider writer's final pick survives"
        );
        std::fs::remove_dir_all(&dir).ok();
    }


    #[test]
    fn a7a_ai_only_state_file_render_bytes() {
        // No viewer key stated: the file is exactly
        // the AI slice's sections, with no leading
        // viewer lines and no invented defaults —
        // the shape a second host's state file takes
        // when the viewer has never written to it.
        let (dir, path) = temp_state_dir("a7a-ai-only");
        let ops = [
            AiStateOp::SetAiProvider(Some("Local".to_string())),
            AiStateOp::SetAiModel {
                provider: "Local".to_string(),
                model: "llama3.2".to_string(),
            },
            AiStateOp::SetAiProviders(vec![AddedProvider {
                name: "Local".to_string(),
                base_url: "http://localhost:11434/v1".to_string(),
                model: String::new(),
                api_key_env: "LOCAL_KEY".to_string(),
                auth: AuthMethod::Env,
                credential: String::new(),
                unknown: Vec::new(),
            }]),
            AiStateOp::SetAiBlocked(vec![BlockedSelection {
                name: "Twin".to_string(),
                reason: "removed".to_string(),
            }]),
        ];
        transact_state(&path, &TransactOpts::default(), &ops).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "ai_provider = \"Local\"\n\n[ai_models]\n\"Local\" = \"llama3.2\"\n\n[[ai_providers]]\nname = \"Local\"\nbase_url = \"http://localhost:11434/v1\"\napi_key_env = \"LOCAL_KEY\"\nmodel = \"\"\n\n[[ai_blocked]]\nname = \"Twin\"\nreason = \"removed\"\n"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

}

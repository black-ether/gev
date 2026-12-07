//! The viewer's persisted state: the choices the last
//! run ended on, remembered for the next one.
//!
//! Beside `theme.toml` in gev's config directory
//! (`<home>/.config/gev/`, resolved exactly as the theme
//! file's home is — see `theme::state_path`) sits a
//! second file, `state.toml`, that the viewer writes
//! itself:
//!
//! ```toml
//! preset = "Matrix"
//! compact = true
//! comments = false
//! ```
//!
//! It records the three choices a viewing run makes: the
//! active theme preset (the `t` key), compact mode
//! (the `c` key) and the comments view (the `m` key). The split from `theme.toml` is
//! deliberate: that file is the user's hand-edited
//! `Custom` definition, never rewritten by the viewer,
//! and the theme file's live-reload watcher keys on it
//! alone — state writes can never be mistaken for theme
//! edits.
//!
//! Persistence is write-through, not write-on-exit:
//! every change to the effective `(preset, compact,
//! comments)` triple is saved as it happens, so a killed terminal
//! leaves the file current.
//!
//! Since A6c-2 the writes go through the safe
//! persistence mechanism (`crate::ai_engine::persist`):
//! a write is a locked transaction that re-reads the
//! file inside the lock and applies only the caller's
//! field-level changes ([`StateOp`]) to the fresh
//! contents, then replaces the file atomically. Two
//! gev processes therefore cannot lose each other's
//! updates the way the old wholesale serialization
//! (held in memory from startup) could. Posture is
//! the caller's policy, implemented in
//! `app::Model::persist_state`: ordinary preferences
//! use a short contention deadline and stay
//! dirty/pending on failure (retried through the
//! event loop, disclosed when they cannot land),
//! while provider definitions are written strictly.
//! A state file that cannot be *read* at startup is
//! still treated as absent (see [`load`]); a file
//! whose contents are malformed when a transaction
//! re-reads it is backed up and rewritten from
//! empty — the backup must succeed first, and the
//! recovery is disclosed (see [`transact_state`]).
//! Nothing here ever panics.
//!
//! Reading is per-field tolerant: a field that is
//! missing or wrong-typed is ignored while its valid
//! sibling still applies; only a file that does not
//! parse as TOML at all yields the wholly empty
//! state. (The `preset` name is carried as the
//! string it is; whether it names a known preset is
//! the app boundary's question, not this layer's.)
//! The
//! startup precedence that consumes this state — stored
//! values first, the ordinary rules as fallback, an
//! explicit `--compact` flag above both — lives in
//! `app::Model::attach_state`; `--dump` runs never
//! reach it and neither read nor write this file.

use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::ai_engine::client::{interpret_auth, AuthMethod};
use crate::ai_engine::persist::{self, PersistError, TransactOpts, TransactOutcome};

/// The remembered choices, each field optional: a field
/// the file does not (validly) state falls back to the
/// ordinary startup rules, independently of its sibling.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PersistedState {
    /// The last run's active preset, as the plain
    /// name string the file stores (`"Matrix"`, …).
    /// The state layer carries the string verbatim —
    /// including a name no current build knows — and
    /// conversion to the theme's preset type happens
    /// at the app boundary (A7b: the state layer no
    /// longer depends on the theme module).
    pub preset: Option<String>,
    /// The last run's compact mode.
    pub compact: Option<bool>,
    /// The last run's view: comments (`true`) or the
    /// physical structure (`false`). Restoring it is
    /// gated — a stored `true` applies only when the
    /// opened file's comment extraction supports a
    /// comments view worth showing (see
    /// `app::Model::attach_state`).
    pub comments: Option<bool>,
    /// The AI panel's remembered choices (provider and
    /// model picks, panel-added providers). Only NAMES
    /// live here — provider names, model ids, and the
    /// NAMES of key environment variables; a key itself
    /// is never state.
    pub ai: AiSlice,
}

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
}

impl AiSlice {
    /// Nothing remembered: the writer then emits
    /// exactly the pre-AI three-line state file.
    pub fn is_empty(&self) -> bool {
        self.provider.is_none()
            && self.models.is_empty()
            && self.providers.is_empty()
            && self.blocked.is_empty()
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

/// The state file's raw shape: every field as an
/// untyped value, so one field's bad type cannot take
/// the others down with it (the wholly-unparseable case
/// is caught one level up, by the TOML parse itself).
#[derive(Deserialize)]
struct RawState {
    preset: Option<toml::Value>,
    compact: Option<toml::Value>,
    comments: Option<toml::Value>,
    ai_provider: Option<toml::Value>,
    ai_models: Option<toml::Value>,
    ai_providers: Option<toml::Value>,
    ai_blocked: Option<toml::Value>,
}

/// Load the persisted state from its default location
/// (beside the theme file). No resolvable home, no
/// file, or an unreadable/corrupt file all yield the
/// empty state — absence is the ordinary case, never
/// an error.
pub fn load() -> PersistedState {
    match state_path() {
        Some(path) => load_from_path(&path),
        None => PersistedState::default(),
    }
}

/// The state file's path under the process
/// environment: the engine's shared resolution
/// (`ai_engine::paths`), the same home chain the
/// theme file's path uses — the state layer does
/// not depend on the theme module for it (A7b).
fn state_path() -> Option<PathBuf> {
    crate::ai_engine::paths::state_path_with(&|name| std::env::var_os(name))
}

/// Load the persisted state from an explicit path (the
/// injectable core the tests use, so no test ever
/// touches the real `$HOME`).
pub fn load_from_path(path: &Path) -> PersistedState {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(_) => PersistedState::default(),
    }
}

/// Parse state text. Never panics: any content yields
/// some `PersistedState`.
fn parse(text: &str) -> PersistedState {
    let Ok(raw) = toml::from_str::<RawState>(text) else {
        return PersistedState::default();
    };
    PersistedState {
        preset: raw.preset.as_ref().and_then(|v| v.as_str()).map(str::to_string),
        compact: raw.compact.as_ref().and_then(|v| v.as_bool()),
        comments: raw.comments.as_ref().and_then(|v| v.as_bool()),
        ai: AiSlice {
            provider: raw
                .ai_provider
                .as_ref()
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            models: parse_ai_models(raw.ai_models.as_ref()),
            providers: parse_ai_providers(raw.ai_providers.as_ref()),
            blocked: parse_ai_blocked(raw.ai_blocked.as_ref()),
        },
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

/// One field-level change to the state file: the
/// unit a state transaction applies to the freshly
/// re-read contents (amendment 2 — a transaction is
/// a delta against the fresh file, never a
/// re-serialization of a held copy, so concurrent
/// changes to *other* fields survive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateOp {
    SetPreset(String),
    SetCompact(bool),
    SetComments(bool),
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
}

impl StateOp {
    fn apply(&self, state: &mut PersistedState) {
        match self {
            StateOp::SetPreset(preset) => state.preset = Some(preset.clone()),
            StateOp::SetCompact(value) => state.compact = Some(*value),
            StateOp::SetComments(value) => state.comments = Some(*value),
            StateOp::SetAiProvider(provider) => state.ai.provider = provider.clone(),
            StateOp::SetAiModel { provider, model } => state.ai.set_model(provider, model),
            StateOp::RemoveAiModel { provider } => {
                state.ai.models.retain(|(name, _)| name != provider)
            }
            StateOp::SetAiProviders(providers) => state.ai.providers = providers.clone(),
            StateOp::SetAiBlocked(blocked) => state.ai.blocked = blocked.clone(),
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
        matches!(self, StateOp::SetAiProviders(_))
    }
}

/// What a committed state transaction did: the
/// outcome, the state the file now holds (the
/// fresh contents with the ops applied — the
/// caller's accurate "known" state), and the
/// recovery facts the caller must disclose.
#[derive(Debug)]
pub struct StateCommit {
    pub outcome: TransactOutcome,
    pub state: PersistedState,
    /// Malformed contents were found and backed up
    /// to this path before the rewrite proceeded
    /// from empty state (D-A6c-1). The caller
    /// discloses the recovery.
    pub backup: Option<PathBuf>,
    /// The replace committed — the state above
    /// **is** the file — but the post-commit
    /// durability step failed, so the write counts
    /// as persisted with its durability
    /// unconfirmed (never as uncommitted).
    pub durability_uncertain: bool,
}

/// A state transaction failure. Malformed
/// *content* is not here: it is recovered inside
/// the transaction (backup-and-proceed) and
/// reported through [`StateCommit::backup`].
#[derive(Debug)]
pub enum StateError {
    /// The sidecar lock file could not be opened
    /// or created. Nothing was written.
    LockUnavailable(io::Error),
    /// Another process held the lock past the
    /// deadline. Nothing was written; the
    /// retryable failure class.
    LockContended,
    /// The file could not be re-read inside the
    /// lock (permissions, I/O). Distinct from
    /// malformed content: an unreadable file is
    /// never backed up or replaced.
    ReadFailed(io::Error),
    /// The contents were malformed but the backup
    /// write failed, so the transaction refused:
    /// the original file is untouched (D-A6c-1:
    /// the backup must succeed before
    /// replacement).
    BackupFailed(io::Error),
    /// A failure before the atomic replace
    /// committed. The file is untouched.
    PreCommit(io::Error),
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StateError::LockUnavailable(e) => {
                write!(f, "the state lock file could not be opened: {e}")
            }
            StateError::LockContended => {
                write!(f, "another gev process is updating the state file")
            }
            StateError::ReadFailed(e) => write!(f, "the state file could not be read: {e}"),
            StateError::BackupFailed(e) => {
                write!(f, "the corrupt state file could not be backed up: {e}")
            }
            StateError::PreCommit(e) => {
                write!(f, "the state update failed before it was committed: {e}")
            }
        }
    }
}

impl std::error::Error for StateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StateError::LockUnavailable(e)
            | StateError::ReadFailed(e)
            | StateError::BackupFailed(e)
            | StateError::PreCommit(e) => Some(e),
            StateError::LockContended => None,
        }
    }
}

/// The transform's private abort channel: the
/// failed backup (the mechanism's own refusal)
/// plus, for a computed transaction, the
/// caller's refusal — kept as two variants so
/// the caller's reason is never mistaken for a
/// mechanism failure.
#[derive(Debug)]
enum StateAbort<E> {
    BackupFailed(io::Error),
    Caller(E),
}

/// Why a computed state transaction
/// ([`transact_state_with`]) did not commit:
/// the caller's own refusal, kept distinct from
/// a failure of the state mechanism itself.
#[derive(Debug)]
pub enum StateTxError<E> {
    /// The caller's computation refused the
    /// fresh state (a validation verdict, a
    /// missing target). Nothing was written.
    Aborted(E),
    /// The state mechanism failed (lock, read,
    /// backup, pre-commit). Nothing was written,
    /// or — for a caller's refusal discovered
    /// only after the fact — see the operation's
    /// own outcome types.
    Failed(StateError),
}

/// A parsed state file: the known state (through
/// the tolerant per-field [`parse`]) plus the
/// top-level keys this version does not know,
/// carried through a rewrite so a newer gev's
/// fields survive an older gev's writes
/// (amendment 4). Unknown keys are split by
/// shape: scalars render inside the scalar
/// block, tables and arrays of tables render
/// after the known tables. Two limitations,
/// stated plainly: unknown keys *nested inside*
/// the known tables (`[ai_models]`,
/// `[[ai_providers]]` entries) are not carried
/// (the tolerant parse owns those tables), and
/// preserved unknowns are re-rendered in this
/// writer's canonical position and formatting,
/// not their original one.
#[derive(Default)]
struct ParsedFile {
    state: PersistedState,
    unknown_scalars: Vec<(String, toml::Value)>,
    unknown_tables: Vec<(String, toml::Value)>,
}

const KNOWN_KEYS: [&str; 7] = [
    "preset",
    "compact",
    "comments",
    "ai_provider",
    "ai_models",
    "ai_providers",
    "ai_blocked",
];

/// Parse state text for a transaction. `Err`
/// means the text is not a TOML document at all
/// — the malformed-content case (the per-field
/// tolerance lives one level down, in [`parse`],
/// and never fails).
fn parse_file(text: &str) -> Result<ParsedFile, ()> {
    let value: toml::Value = toml::from_str(text).map_err(|_| ())?;
    let mut file = ParsedFile {
        state: parse(text),
        ..ParsedFile::default()
    };
    if let Some(table) = value.as_table() {
        for (key, val) in table {
            if KNOWN_KEYS.contains(&key.as_str()) {
                continue;
            }
            if is_table_class(val) {
                file.unknown_tables.push((key.clone(), val.clone()));
            } else {
                file.unknown_scalars.push((key.clone(), val.clone()));
            }
        }
    }
    Ok(file)
}

/// Serialize one table-class unknown key of an
/// `[[ai_providers]]` entry as a fragment rooted at
/// a synthetic `ai_providers` table, so the
/// serializer emits the `[ai_providers.<key>]` (or
/// `[[ai_providers.<key>]]`) headers that attach the
/// value to the most recent entry. Like
/// [`render_fragment`], a pathological value
/// degrades to dropping this key rather than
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

fn is_table_class(value: &toml::Value) -> bool {
    match value {
        toml::Value::Table(_) => true,
        toml::Value::Array(items) => !items.is_empty() && items.iter().all(|item| item.is_table()),
        _ => false,
    }
}

/// Serialize a fragment of preserved unknown
/// keys (a one-off table holding just them).
/// A value that came out of a parsed document
/// always serializes; the empty fallback exists
/// only so a pathological value degrades to
/// dropping the unknowns rather than failing
/// the whole write.
fn render_fragment(entries: &[(String, toml::Value)]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut map = toml::map::Map::new();
    for (key, value) in entries {
        map.insert(key.clone(), value.clone());
    }
    toml::to_string(&toml::Value::Table(map)).unwrap_or_default()
}

/// Render a state exactly as the historical
/// writer did: the fields the state states, in
/// the canonical order, with the AI slice's
/// sections after the scalars. For a fully
/// stated state the bytes are byte-identical to
/// the pre-A6c-2 writer's output for the same
/// logical state (the §9.2 equivalence the
/// tests pin). Fields the state does not state
/// are omitted — a transaction never invents
/// values for fields its ops did not touch.
fn render(state: &PersistedState, file: &ParsedFile) -> String {
    let mut text = String::new();
    if let Some(preset) = &state.preset {
        text.push_str(&format!("preset = {}\n", basic_string(preset)));
    }
    if let Some(compact) = state.compact {
        text.push_str(&format!("compact = {compact}\n"));
    }
    if let Some(comments) = state.comments {
        text.push_str(&format!("comments = {comments}\n"));
    }
    let ai = &state.ai;
    if let Some(provider) = &ai.provider {
        text.push_str(&format!("ai_provider = {}\n", basic_string(provider)));
    }
    text.push_str(&render_fragment(&file.unknown_scalars));
    if !ai.models.is_empty() {
        let mut models = ai.models.clone();
        models.sort();
        text.push_str("\n[ai_models]\n");
        for (name, model) in models {
            text.push_str(&format!(
                "{} = {}\n",
                basic_string(&name),
                basic_string(&model)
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
                basic_string(provider.auth.as_str())
            ));
        }
        if !provider.credential.is_empty() {
            auth_lines.push_str(&format!(
                "credential = {}\n",
                basic_string(&provider.credential)
            ));
        }
        text.push_str(&format!(
            "\n[[ai_providers]]\nname = {}\nbase_url = {}\napi_key_env = {}\n{}model = {}\n",
            basic_string(&provider.name),
            basic_string(&provider.base_url),
            basic_string(&provider.api_key_env),
            auth_lines,
            basic_string(&provider.model),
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
            if !is_table_class(value) {
                let entry = (key.clone(), value.clone());
                text.push_str(&render_fragment(std::slice::from_ref(&entry)));
            }
        }
        for (key, value) in &provider.unknown {
            if is_table_class(value) {
                text.push_str(&render_entry_table_fragment(key, value));
            }
        }
    }
    for blocked in &ai.blocked {
        text.push_str(&format!(
            "\n[[ai_blocked]]\nname = {}\nreason = {}\n",
            basic_string(&blocked.name),
            basic_string(&blocked.reason),
        ));
    }
    for entry in &file.unknown_tables {
        text.push('\n');
        text.push_str(&render_fragment(std::slice::from_ref(entry)));
    }
    text
}

/// Write a byte-exact backup of a malformed
/// state file beside it: `state.toml.bak`, then
/// `state.toml.bak-1`, `-2`, … — the first name
/// that does not exist, so an earlier incident's
/// backup is never overwritten. The sequence is
/// bounded at ten generations: far beyond any
/// plausible run of corruption incidents, and
/// the bound makes "every candidate blocked" a
/// reachable refusal rather than an infinite
/// search. The write is create-only and synced
/// (the mechanism's [`persist::create_new_file`]);
/// any I/O error fails the backup, and with it
/// the transaction.
fn write_backup(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let mut base_name = path.as_os_str().to_owned();
    base_name.push(".bak");
    let base = PathBuf::from(base_name);
    for i in 0..10 {
        let candidate = if i == 0 {
            base.clone()
        } else {
            let mut name = base.as_os_str().to_owned();
            name.push(format!("-{i}"));
            PathBuf::from(name)
        };
        match persist::create_new_file(&candidate, bytes) {
            Ok(true) => return Ok(candidate),
            Ok(false) => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many state file backups",
    ))
}

/// Run one state transaction: apply `ops`, in
/// order, to the state file at `path` through
/// the safe persistence mechanism. The file is
/// re-read inside the lock; the ops apply to
/// *that* state; the result is rendered over
/// the fresh contents (unknown fields
/// preserved — see [`ParsedFile`]). When the
/// rendered bytes equal the current bytes the
/// transaction is [`TransactOutcome::Unchanged`]
/// and no replacement or fsync happens.
///
/// Malformed contents (not UTF-8, or not a
/// TOML document) are recovered, D-A6c-1: the
/// original bytes are backed up beside the
/// file (see [`write_backup`]) and the ops
/// apply to the empty state; the backup path
/// rides back in [`StateCommit::backup`] for
/// the caller to disclose. If the backup
/// cannot be written the transaction refuses
/// with [`StateError::BackupFailed`] and the
/// original is untouched. An *unreadable* file
/// (a read error inside the lock) is a
/// different fact: [`StateError::ReadFailed`],
/// no backup, no replacement.
pub fn transact_state(
    path: &Path,
    opts: &TransactOpts,
    ops: &[StateOp],
) -> Result<StateCommit, StateError> {
    let ops = ops.to_vec();
    let compute = move |_: &PersistedState| -> Result<(Vec<StateOp>, ()), std::convert::Infallible> {
        Ok((ops, ()))
    };
    match transact_state_impl(path, opts, compute) {
        Ok((commit, ())) => Ok(commit),
        Err(StateTxError::Failed(e)) => Err(e),
        Err(StateTxError::Aborted(never)) => match never {},
    }
}

/// Run one state transaction whose ops are
/// *computed from the freshly re-read state,
/// inside the lock* (A6f-2): the computation
/// receives the fresh [`PersistedState`] — the
/// same contents the returned ops then apply
/// to — so a caller can validate against the
/// state as it stands at the decision point
/// (the provider-management layer's
/// validation-inside-the-transaction rule) and
/// refuse with its own typed reason, which
/// rides back as [`StateTxError::Aborted`]
/// with nothing written. Everything else —
/// malformed-content recovery, unknown-key
/// preservation, the committed-with-uncertain-
/// durability rule — is [`transact_state`]'s
/// machinery, shared: this is the same
/// transaction with a computed delta, not a
/// second writer. The computation also returns
/// a value (facts gathered from the fresh
/// state), which rides back beside the commit.
pub fn transact_state_with<T, E>(
    path: &Path,
    opts: &TransactOpts,
    compute: impl FnOnce(&PersistedState) -> Result<(Vec<StateOp>, T), E>,
) -> Result<(StateCommit, T), StateTxError<E>> {
    transact_state_impl(path, opts, compute)
}

/// The shared body of [`transact_state`] and
/// [`transact_state_with`]: one locked
/// transaction, the delta computed from the
/// fresh contents.
fn transact_state_impl<T, E>(
    path: &Path,
    opts: &TransactOpts,
    compute: impl FnOnce(&PersistedState) -> Result<(Vec<StateOp>, T), E>,
) -> Result<(StateCommit, T), StateTxError<E>> {
    #[cfg(test)]
    TRANSACT_COUNT.with(|count| count.set(count.get() + 1));
    let mut produced: Option<(PersistedState, Option<PathBuf>)> = None;
    let mut computed: Option<T> = None;
    let result = persist::transact_bytes(path, opts, |current| {
        let (mut file, mut backup) = match current {
            None => (ParsedFile::default(), None),
            Some(bytes) => {
                let parsed = std::str::from_utf8(bytes)
                    .map_err(|_| ())
                    .and_then(|text| parse_file(text));
                match parsed {
                    Ok(file) => (file, None),
                    Err(()) => {
                        // Malformed content:
                        // backup-and-proceed.
                        let backup_path =
                            write_backup(path, bytes).map_err(StateAbort::BackupFailed)?;
                        (ParsedFile::default(), Some(backup_path))
                    }
                }
            }
        };
        let (ops, value) = compute(&file.state).map_err(StateAbort::Caller)?;
        computed = Some(value);
        let mut state = std::mem::take(&mut file.state);
        for op in &ops {
            op.apply(&mut state);
        }
        let text = render(&state, &file);
        produced = Some((state, backup.take()));
        if current.is_some_and(|bytes| bytes == text.as_bytes()) {
            Ok(None)
        } else {
            Ok(Some(text.into_bytes()))
        }
    });
    let mut committed = |outcome: TransactOutcome, durability_uncertain: bool| {
        let (state, backup) = produced.take().unwrap_or_default();
        StateCommit {
            outcome,
            state,
            backup,
            durability_uncertain,
        }
    };
    match result {
        Ok(outcome) => Ok((
            committed(outcome, false),
            computed.expect("a committed transaction ran its computation"),
        )),
        // The replace committed; only the
        // durability confirmation failed. The
        // produced state IS the file: report it
        // as committed, flagged (amendment 5).
        Err(PersistError::PostCommitDurability(_)) => Ok((
            committed(TransactOutcome::Written, true),
            computed.expect("a committed transaction ran its computation"),
        )),
        Err(PersistError::Aborted(StateAbort::BackupFailed(e))) => {
            Err(StateTxError::Failed(StateError::BackupFailed(e)))
        }
        Err(PersistError::Aborted(StateAbort::Caller(e))) => Err(StateTxError::Aborted(e)),
        Err(PersistError::LockUnavailable(e)) => {
            Err(StateTxError::Failed(StateError::LockUnavailable(e)))
        }
        Err(PersistError::LockContended) => {
            Err(StateTxError::Failed(StateError::LockContended))
        }
        Err(PersistError::ReadFailed(e)) => {
            Err(StateTxError::Failed(StateError::ReadFailed(e)))
        }
        Err(PersistError::PreCommit(e)) => {
            Err(StateTxError::Failed(StateError::PreCommit(e)))
        }
        Err(PersistError::MalformedContent) => {
            unreachable!("the byte form imposes no UTF-8 condition")
        }
    }
}

// Test-only count of `transact_state` calls on
// this thread (the per-action transaction
// measurement in the app tests). Thread-local
// so parallel tests never inflate each other.
#[cfg(test)]
thread_local! {
    static TRANSACT_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub fn transact_count() -> u64 {
    TRANSACT_COUNT.with(|count| count.get())
}

/// Escape a string as a TOML basic string (the subset
/// the state writer emits).
fn basic_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The state file's path for a run that persists (the
/// same resolution `load` reads from), so `main` can
/// hand the model the path its writes belong to.
pub fn path() -> Option<PathBuf> {
    state_path()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a6f3_blocked_records_parse_render_and_round_trip() {
        // Parse: the [[ai_blocked]] records read
        // tolerantly (a nameless entry drops, its
        // sibling stands).
        let state = parse(
            "[[ai_blocked]]\nname = \"Twin\"\nreason = \"removed; a twin stands in\"\n\n[[ai_blocked]]\nreason = \"no name\"\n",
        );
        assert_eq!(
            state.ai.blocked,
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
            &[StateOp::SetAiBlocked(vec![BlockedSelection {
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
        assert_eq!(load_from_path(&path).ai.blocked.len(), 1);
        transact_state(&path, &opts, &[StateOp::SetAiBlocked(Vec::new())]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("ai_blocked"), "{text}");
        assert!(load_from_path(&path).ai.blocked.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn parse_reads_both_fields() {
        let state = parse("preset = \"Matrix\"\ncompact = true\n");
        assert_eq!(state.preset, Some("Matrix".to_string()));
        assert_eq!(state.compact, Some(true));
        assert_eq!(state.comments, None);
        let state = parse("preset = \"Custom\"\ncompact = false\n");
        assert_eq!(state.preset, Some("Custom".to_string()));
        assert_eq!(state.compact, Some(false));
    }

    #[test]
    fn parse_reads_the_comments_field_independently() {
        let state = parse("comments = true\n");
        assert_eq!(state.comments, Some(true));
        assert_eq!(state.preset, None);
        assert_eq!(state.compact, None);
        // A wrong-typed comments field is ignored while
        // its valid siblings still apply.
        let state = parse("preset = \"Matrix\"\ncomments = \"yes\"\n");
        assert_eq!(state.preset, Some("Matrix".to_string()));
        assert_eq!(state.comments, None);
    }

    #[test]
    fn parse_applies_a_lone_field_and_defaults_the_other() {
        let state = parse("compact = true\n");
        assert_eq!(state.preset, None);
        assert_eq!(state.compact, Some(true));
        let state = parse("preset = \"Bare\"\n");
        assert_eq!(state.preset, Some("Bare".to_string()));
        assert_eq!(state.compact, None);
        // Unrelated keys are simply not state.
        let state = parse("something_else = 3\n");
        assert_eq!(state, PersistedState::default());
    }

    #[test]
    fn parse_carries_an_unknown_preset_name_but_keeps_compact() {
        // Re-based at A7b (was
        // `parse_ignores_an_unknown_preset_name_…`):
        // the state layer now carries the preset as
        // the plain string it stores, so an unknown
        // name survives this layer verbatim; the
        // ignoring happens one layer up, where the
        // app boundary converts the string to the
        // theme's preset type and an unknown name
        // converts to nothing. The file's semantics
        // are unchanged — an unknown name is never
        // applied — only the layer that drops it
        // moved.
        let state = parse("preset = \"Nope\"\ncompact = true\n");
        assert_eq!(state.preset, Some("Nope".to_string()));
        assert_eq!(state.compact, Some(true));
    }

    #[test]
    fn parse_ignores_wrong_typed_fields_per_field() {
        let state = parse("preset = 3\ncompact = true\n");
        assert_eq!(state.preset, None);
        assert_eq!(state.compact, Some(true));
        let state = parse("preset = \"Matrix\"\ncompact = \"yes\"\n");
        assert_eq!(state.preset, Some("Matrix".to_string()));
        assert_eq!(state.compact, None);
    }

    #[test]
    fn parse_of_garbage_is_the_empty_state() {
        for text in ["", "not [valid toml", "preset = ", "\u{0}\u{1}"] {
            assert_eq!(parse(text), PersistedState::default(), "{text:?}");
        }
    }

    #[test]
    fn load_from_a_missing_or_corrupt_path_is_the_empty_state() {
        let dir = std::env::temp_dir().join(format!("gev-state-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("state.toml");
        assert_eq!(load_from_path(&path), PersistedState::default());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "broken [toml, definitely").unwrap();
        assert_eq!(load_from_path(&path), PersistedState::default());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_then_load_round_trips_and_creates_the_directory() {
        // A6c-2: the seed writer is the state
        // transaction (the wholesale writers are
        // gone); the assertions are the ones the
        // old `save_to_path` test made.
        let dir = std::env::temp_dir().join(format!("gev-state-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // A nested path: the transaction creates
        // the config directory itself.
        let path = dir.join(".config").join("gev").join("state.toml");
        let ops = [
            StateOp::SetPreset("Matrix".to_string()),
            StateOp::SetCompact(true),
            StateOp::SetComments(true),
        ];
        transact_state(&path, &TransactOpts::default(), &ops).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "preset = \"Matrix\"\ncompact = true\ncomments = true\n"
        );
        assert_eq!(
            load_from_path(&path),
            PersistedState {
                preset: Some("Matrix".to_string()),
                compact: Some(true),
                comments: Some(true),
                ai: AiSlice::default(),
            }
        );
        // A second write replaces the values.
        let ops = [
            StateOp::SetPreset("Default".to_string()),
            StateOp::SetCompact(false),
            StateOp::SetComments(false),
        ];
        transact_state(&path, &TransactOpts::default(), &ops).unwrap();
        assert_eq!(
            load_from_path(&path),
            PersistedState {
                preset: Some("Default".to_string()),
                compact: Some(false),
                comments: Some(false),
                ai: AiSlice::default(),
            }
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn parse_reads_the_ai_slice_per_field() {
        let state = parse(
            "preset = \"Matrix\"\nai_provider = \"Local\"\n\n[ai_models]\n\"OpenRouter\" = \"vendor/x\"\n\"Local\" = 3\n\n[[ai_providers]]\nname = \"Local\"\nbase_url = \"http://localhost:11434/v1\"\n",
        );
        assert_eq!(state.preset, Some("Matrix".to_string()));
        assert_eq!(state.ai.provider.as_deref(), Some("Local"));
        assert_eq!(
            state.ai.models,
            vec![("OpenRouter".to_string(), "vendor/x".to_string())],
            "the wrong-typed model entry drops, its sibling stays"
        );
        assert_eq!(state.ai.providers.len(), 1);
        assert_eq!(state.ai.providers[0].name, "Local");
        assert_eq!(state.ai.providers[0].model, "");
        assert_eq!(state.ai.providers[0].api_key_env, "");
        // A provider entry without an endpoint drops.
        let state = parse("[[ai_providers]]\nname = \"NoUrl\"\n");
        assert!(state.ai.providers.is_empty());
        // Nothing AI-shaped at all: the empty slice.
        let state = parse("compact = true\n");
        assert_eq!(state.ai, AiSlice::default());
    }

    /// Seed a state file with a full logical
    /// state, expressed as the field-level ops a
    /// caller composes (the A6c-2 replacement for
    /// the removed wholesale writer in these
    /// tests).
    fn write_state(path: &Path, preset: &str, compact: bool, comments: bool, ai: &AiSlice) {
        let mut ops = vec![
            StateOp::SetPreset(preset.to_string()),
            StateOp::SetCompact(compact),
            StateOp::SetComments(comments),
            StateOp::SetAiProvider(ai.provider.clone()),
            StateOp::SetAiProviders(ai.providers.clone()),
        ];
        for (provider, model) in &ai.models {
            ops.push(StateOp::SetAiModel {
                provider: provider.clone(),
                model: model.clone(),
            });
        }
        transact_state(path, &TransactOpts::default(), &ops).unwrap();
    }

    #[test]
    fn write_with_an_empty_ai_slice_is_the_historical_format() {
        // The §9.2 byte-equivalence fixture: a
        // transaction that states the full triple
        // and nothing else produces exactly the
        // historical three lines.
        let dir = std::env::temp_dir().join(format!("gev-state-ai0-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("state.toml");
        write_state(&path, "Default", false, false, &AiSlice::default());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "preset = \"Default\"\ncompact = false\ncomments = false\n"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_round_trips_the_ai_slice() {
        let dir = std::env::temp_dir().join(format!("gev-state-ai1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("state.toml");
        let mut ai = AiSlice {
            provider: Some("Local".to_string()),
            ..AiSlice::default()
        };
        ai.set_model("OpenRouter", "vendor/x");
        ai.set_model("Local", "llama3.1");
        ai.set_model("Local", "llama3.2");
        ai.providers.push(AddedProvider {
            name: "Local".to_string(),
            base_url: "http://localhost:11434/v1".to_string(),
            model: String::new(),
            api_key_env: String::new(),
            auth: AuthMethod::None,
            credential: String::new(),
            unknown: Vec::new(),
        });
        write_state(&path, "Bare", true, false, &ai);
        // The §9.2 byte-equivalence fixture for a
        // full state: the transaction's bytes are
        // the old wholesale writer's bytes for
        // the same logical state, exactly.
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "preset = \"Bare\"\ncompact = true\ncomments = false\nai_provider = \"Local\"\n\n[ai_models]\n\"Local\" = \"llama3.2\"\n\"OpenRouter\" = \"vendor/x\"\n\n[[ai_providers]]\nname = \"Local\"\nbase_url = \"http://localhost:11434/v1\"\napi_key_env = \"\"\nmodel = \"\"\n"
        );
        let back = load_from_path(&path);
        assert_eq!(back.preset, Some("Bare".to_string()));
        ai.models.sort();
        assert_eq!(
            back.ai, ai,
            "the slice round-trips (models canonicalised sorted)"
        );
        assert_eq!(back.ai.model_for("Local"), Some("llama3.2"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a6d_fallback_auth_fields_round_trip_and_reject() {
        // A6d field survival at the state boundary:
        // a stored fallback definition writes its
        // auth lines (the append block's rule) and
        // parses back to the identical definition.
        let (dir, path) = temp_state_dir("a6d-auth");
        let mut ai = AiSlice {
            provider: Some("Vault".to_string()),
            ..AiSlice::default()
        };
        ai.providers.push(AddedProvider {
            name: "Vault".to_string(),
            base_url: "https://vault.example/v1".to_string(),
            model: "v1".to_string(),
            api_key_env: String::new(),
            auth: AuthMethod::Stored,
            credential: "vault-main".to_string(),
            unknown: Vec::new(),
        });
        write_state(&path, "Default", false, false, &ai);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("auth = \"stored\"\ncredential = \"vault-main\"\n"),
            "the stored entry carries both auth lines:\n{text}"
        );
        assert_eq!(load_from_path(&path).ai, ai, "the definition round-trips");
        // A legacy entry (no auth lines, a named
        // variable) parses with the derived method.
        let state = parse(
            "[[ai_providers]]\nname = \"Leg\"\nbase_url = \"https://leg.example/v1\"\napi_key_env = \"LEG_KEY\"\n",
        );
        assert_eq!(state.ai.providers.len(), 1);
        assert_eq!(state.ai.providers[0].auth, AuthMethod::Env);
        // An explicitly invalid auth shape is
        // dropped at parse — never carried as a
        // keyless entry (the strict posture).
        for text in [
            "[[ai_providers]]\nname = \"S\"\nbase_url = \"https://s.example/v1\"\nauth = \"stored\"\n",
            "[[ai_providers]]\nname = \"S\"\nbase_url = \"https://s.example/v1\"\nauth = \"bogus\"\napi_key_env = \"S_KEY\"\n",
        ] {
            let state = parse(text);
            assert!(
                state.ai.providers.is_empty(),
                "the invalid entry drops: {text}"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a6a_state_writes_preserve_the_view_triple_across_ai_slice_writes() {
        // A6a characterization, re-based on the
        // A6c-2 transaction writer (the wholesale
        // `save_full` it originally pinned is
        // removed): an AI-slice change must carry
        // the view triple through untouched — now
        // by construction, since the second write
        // applies only AI-slice ops to the fresh
        // file — and the whole state (triple +
        // slice) must round-trip exactly at each
        // step. The assertions are the A6a ones,
        // unchanged.
        let dir = std::env::temp_dir().join(format!("gev-state-a6a1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("state.toml");
        let mut ai = AiSlice {
            provider: Some("Local".to_string()),
            ..AiSlice::default()
        };
        ai.set_model("OpenRouter", "vendor/x");
        ai.providers.push(AddedProvider {
            name: "Local".to_string(),
            base_url: "http://localhost:11434/v1".to_string(),
            model: String::new(),
            api_key_env: String::new(),
            auth: AuthMethod::None,
            credential: String::new(),
            unknown: Vec::new(),
        });
        write_state(&path, "Matrix", true, true, &ai);
        let mut expected_ai = ai.clone();
        expected_ai.models.sort();
        assert_eq!(
            load_from_path(&path),
            PersistedState {
                preset: Some("Matrix".to_string()),
                compact: Some(true),
                comments: Some(true),
                ai: expected_ai,
            },
            "the full state round-trips"
        );
        // A second write that changes ONLY the AI
        // slice (a new active provider and override —
        // the shape of a switcher write) preserves
        // the triple byte-for-byte in the re-read
        // state.
        let ops = [
            StateOp::SetAiProvider(Some("OpenRouter".to_string())),
            StateOp::SetAiModel {
                provider: "Local".to_string(),
                model: "llama3.2".to_string(),
            },
        ];
        transact_state(&path, &TransactOpts::default(), &ops).unwrap();
        let back = load_from_path(&path);
        assert_eq!(back.preset, Some("Matrix".to_string()));
        assert_eq!(back.compact, Some(true));
        assert_eq!(back.comments, Some(true));
        let mut expected_ai2 = ai.clone();
        expected_ai2.provider = Some("OpenRouter".to_string());
        expected_ai2.set_model("Local", "llama3.2");
        expected_ai2.models.sort();
        assert_eq!(back.ai, expected_ai2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a6a_state_writes_round_trip_ai_strings_that_need_escaping() {
        // A6a characterization: the writer escapes
        // the AI slice's strings as TOML basic
        // strings; values carrying quotes, backslashes
        // and non-ASCII text must come back verbatim —
        // provider/model names are user-typed and the
        // management surface will lean on this
        // round-trip. (Re-based on the transaction
        // writer in A6c-2; assertions unchanged.)
        let dir = std::env::temp_dir().join(format!("gev-state-a6a2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("state.toml");
        let mut ai = AiSlice {
            provider: Some("We \"ird\" \\ Name".to_string()),
            ..AiSlice::default()
        };
        ai.set_model("We \"ird\" \\ Name", "vendor\\x");
        ai.providers.push(AddedProvider {
            name: "Uni→名".to_string(),
            base_url: "http://localhost:11434/v1".to_string(),
            model: "m\"odel".to_string(),
            api_key_env: "KEY\\ENV".to_string(),
            auth: AuthMethod::Env,
            credential: String::new(),
            unknown: Vec::new(),
        });
        write_state(&path, "Default", false, false, &ai);
        let back = load_from_path(&path);
        let mut expected = ai.clone();
        expected.models.sort();
        assert_eq!(back.ai, expected);
        assert_eq!(back.ai.model_for("We \"ird\" \\ Name"), Some("vendor\\x"));
        std::fs::remove_dir_all(&dir).ok();
    }

    // ---------- A6c-2 adopter pins ----------

    fn temp_state_dir(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("gev-state-a6c2-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.toml");
        (dir, path)
    }

    #[test]
    fn transact_on_a_malformed_file_backs_up_and_proceeds() {
        // D-A6c-1: malformed content is backed up
        // byte-exactly, the ops apply to the empty
        // state, and the commit reports the backup
        // for the caller to disclose.
        let (dir, path) = temp_state_dir("malformed");
        let garbage = "broken [toml, definitely";
        std::fs::write(&path, garbage).unwrap();
        let commit = transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap();
        let backup = commit.backup.expect("the recovery is reported");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), garbage);
        assert_eq!(backup.file_name().unwrap(), "state.toml.bak");
        assert_eq!(commit.state.compact, Some(true));
        assert_eq!(load_from_path(&path).compact, Some(true));
        // A second incident keeps the first
        // backup: the next name is taken.
        std::fs::write(&path, "also [broken").unwrap();
        let commit = transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(false)],
        )
        .unwrap();
        assert_eq!(
            commit.backup.unwrap().file_name().unwrap(),
            "state.toml.bak-1"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("state.toml.bak")).unwrap(),
            garbage
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn transact_refuses_when_the_backup_cannot_be_written() {
        // D-A6c-1: the backup must succeed BEFORE
        // replacement. Every candidate backup name
        // exists as a directory, so each
        // create-only backup write fails — the
        // transaction refuses and the original is
        // byte-identical.
        let (dir, path) = temp_state_dir("backupfail");
        let garbage = "broken [toml, definitely";
        std::fs::write(&path, garbage).unwrap();
        std::fs::create_dir(dir.join("state.toml.bak")).unwrap();
        for i in 1..10 {
            std::fs::create_dir(dir.join(format!("state.toml.bak-{i}"))).unwrap();
        }
        let err = transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap_err();
        assert!(
            matches!(err, StateError::BackupFailed(_)),
            "expected BackupFailed, got {err:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), garbage);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn transact_distinguishes_unreadable_from_malformed() {
        // An unreadable target (here: a directory
        // where the file belongs) is ReadFailed —
        // never backed up, never replaced. A path
        // under a regular file fails before the
        // commit point. Neither is the malformed
        // path.
        let (dir, path) = temp_state_dir("unreadable");
        std::fs::create_dir(&path).unwrap();
        let err = transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap_err();
        assert!(
            matches!(err, StateError::ReadFailed(_)),
            "expected ReadFailed, got {err:?}"
        );
        assert!(path.is_dir(), "the directory is untouched");
        assert!(!dir.join("state.toml.bak").exists(), "no backup was made");

        let blocker = dir.join("blocker");
        std::fs::write(&blocker, "a file, not a directory").unwrap();
        let impossible = blocker.join("state.toml");
        let err = transact_state(
            &impossible,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                StateError::LockUnavailable(_) | StateError::PreCommit(_)
            ),
            "expected a pre-commit failure class, got {err:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn transact_preserves_unknown_valid_fields() {
        // Amendment 4: top-level keys this
        // version does not know survive a write,
        // in both shapes (scalar and table), and
        // the render is stable — repeating the
        // same op is Unchanged, no replacement.
        let (dir, path) = temp_state_dir("unknown");
        std::fs::write(
            &path,
            "preset = \"Matrix\"\ncompact = false\ncomments = false\nfuture_flag = true\nfuture_note = \"keep me\"\n\n[future_table]\nlevel = 3\n\n[[future_entries]]\nname = \"one\"\n",
        )
        .unwrap();
        let commit = transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap();
        assert_eq!(commit.outcome, TransactOutcome::Written);
        let text = std::fs::read_to_string(&path).unwrap();
        let value: toml::Value = toml::from_str(&text).unwrap();
        let table = value.as_table().unwrap();
        assert_eq!(table["compact"], toml::Value::Boolean(true));
        assert_eq!(table["future_flag"], toml::Value::Boolean(true));
        assert_eq!(table["future_note"], toml::Value::String("keep me".into()));
        assert_eq!(table["future_table"]["level"], toml::Value::Integer(3));
        assert_eq!(
            table["future_entries"][0]["name"],
            toml::Value::String("one".into())
        );
        // Idempotent: the same op again renders
        // the same bytes, so nothing is replaced.
        let commit = transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap();
        assert_eq!(commit.outcome, TransactOutcome::Unchanged);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a6f1_state_rewrite_preserves_unknowns_nested_in_ai_providers() {
        // FLIPPED at A6g step 0 (was:
        // `a6f1_state_rewrite_drops_unknowns_nested_in_ai_providers`).
        // The A6f-1 evidence pin recorded the gap —
        // the renderer preserved unknown TOP-LEVEL
        // keys but dropped unknown keys nested
        // inside an [[ai_providers]] entry — as
        // decision-contingent. A6g carried
        // requirement 4 closed the gap: nested
        // unknowns are now parsed into the entry's
        // preservation cargo and re-rendered
        // semantically (parsed values, equivalent
        // rendering; byte-exact formatting is NOT
        // promised and no span writer was built).
        // Same fixture as the evidence pin; the
        // assertions now pin preservation.
        let (dir, path) = temp_state_dir("a6f1-nested");
        std::fs::write(
            &path,
            "preset = \"Matrix\"\ncompact = false\ncomments = false\nfuture_flag = true\n\n[[ai_providers]]\nname = \"Solo\"\nbase_url = \"https://solo.example/v1\"\napi_key_env = \"\"\nmodel = \"solo/m\"\nx_future_field = \"hand-added\"\n",
        )
        .unwrap();
        let commit = transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap();
        assert_eq!(commit.outcome, TransactOutcome::Written);
        let text = std::fs::read_to_string(&path).unwrap();
        let value: toml::Value = toml::from_str(&text).unwrap();
        let table = value.as_table().unwrap();
        // The top-level unknown survives...
        assert_eq!(table["future_flag"], toml::Value::Boolean(true));
        // ...the entry's known fields survive...
        let entry = &table["ai_providers"][0];
        assert_eq!(entry["name"], toml::Value::String("Solo".into()));
        assert_eq!(entry["model"], toml::Value::String("solo/m".into()));
        // ...and the nested unknown survives with
        // its value — the A6f-1 asymmetry is closed.
        assert_eq!(
            entry["x_future_field"],
            toml::Value::String("hand-added".into())
        );
        // The cargo is on the parsed entry itself,
        // in the state layer's own shape.
        let back = load_from_path(&path);
        assert_eq!(
            back.ai.providers[0].unknown,
            vec![(
                "x_future_field".to_string(),
                toml::Value::String("hand-added".into())
            )]
        );
        // Rendering is a fixed point: the same
        // transaction again changes nothing.
        let commit = transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap();
        assert_eq!(commit.outcome, TransactOutcome::Unchanged);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a6g_state_rewrite_preserves_nested_tables_arrays_and_scalars() {
        // A6g step 0 round-trip pins: every value
        // shape an unknown key inside an
        // [[ai_providers]] entry can carry —
        // scalars, an array of scalars, a nested
        // table, an array of tables — survives a
        // rewrite semantically (compared as parsed
        // values), and each entry's cargo stays
        // attached to ITS entry (the table-fragment
        // headers bind to the most recent array
        // element, so emission order is part of the
        // contract this pins).
        let (dir, path) = temp_state_dir("a6g-nested-shapes");
        std::fs::write(
            &path,
            "compact = false\n\n[[ai_providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\napi_key_env = \"\"\nmodel = \"one/m\"\nx_count = 3\nx_ratio = 1.5\nx_flag = true\nx_tags = [\"a\", \"b\"]\n[ai_providers.x_limits]\nper_day = 10\n[[ai_providers.x_routes]]\npath = \"/a\"\nweight = 1\n[[ai_providers.x_routes]]\npath = \"/b\"\nweight = 2\n\n[[ai_providers]]\nname = \"Two\"\nbase_url = \"https://two.example/v1\"\napi_key_env = \"\"\nmodel = \"two/m\"\nx_note = \"second entry's own\"\n",
        )
        .unwrap();
        let commit = transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap();
        assert_eq!(commit.outcome, TransactOutcome::Written);
        let text = std::fs::read_to_string(&path).unwrap();
        let value: toml::Value = toml::from_str(&text).unwrap();
        let entries = value["ai_providers"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        let one = &entries[0];
        assert_eq!(one["x_count"], toml::Value::Integer(3));
        assert_eq!(one["x_ratio"], toml::Value::Float(1.5));
        assert_eq!(one["x_flag"], toml::Value::Boolean(true));
        assert_eq!(
            one["x_tags"],
            toml::Value::Array(vec![
                toml::Value::String("a".into()),
                toml::Value::String("b".into())
            ])
        );
        assert_eq!(one["x_limits"]["per_day"], toml::Value::Integer(10));
        let routes = one["x_routes"].as_array().unwrap();
        assert_eq!(routes.len(), 2);
        assert_eq!(routes[0]["path"], toml::Value::String("/a".into()));
        assert_eq!(routes[1]["weight"], toml::Value::Integer(2));
        // Nothing of One's leaked into Two, and
        // Two's own unknown rode along.
        let two = &entries[1];
        assert!(two.get("x_limits").is_none());
        assert!(two.get("x_count").is_none());
        assert_eq!(
            two["x_note"],
            toml::Value::String("second entry's own".into())
        );
        // Fixed point, as with the flipped pin.
        let commit = transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap();
        assert_eq!(commit.outcome, TransactOutcome::Unchanged);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn transact_with_no_effective_change_writes_nothing() {
        // Safeguard: a transaction whose result
        // equals the current bytes performs no
        // replacement (the mechanism's Unchanged).
        let (dir, path) = temp_state_dir("nochange");
        write_state(&path, "Matrix", true, false, &AiSlice::default());
        let before = std::fs::read_to_string(&path).unwrap();
        let commit = transact_state(
            &path,
            &TransactOpts::default(),
            &[
                StateOp::SetCompact(true),
                StateOp::SetPreset("Matrix".to_string()),
            ],
        )
        .unwrap();
        assert_eq!(commit.outcome, TransactOutcome::Unchanged);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The in-situ adoption latency: a full
    /// state transaction (lock + fresh read +
    /// render + fsync + rename + directory
    /// fsync). Asserts only that every write
    /// landed; prints the medians for the record
    /// (`--nocapture`). Measured twice: in the
    /// temp dir (tmpfs on this machine — fsync
    /// is nearly free there, so the figure is a
    /// floor) and in a scratch dir on the crate's
    /// own filesystem (the real config-dir
    /// conditions the panel's 100 ms preference
    /// deadline lives against).
    #[test]
    fn state_transaction_latency_measurement() {
        fn measure(path: &Path) -> std::time::Duration {
            // Seeded compact=true so the first
            // alternating write (false) is a real
            // change, and every sample replaces.
            write_state(path, "Default", true, false, &AiSlice::default());
            const SAMPLES: u32 = 51;
            let mut durations = Vec::new();
            for i in 1..=SAMPLES {
                let start = std::time::Instant::now();
                let commit = transact_state(
                    path,
                    &TransactOpts::default(),
                    &[StateOp::SetCompact(i % 2 == 0)],
                )
                .unwrap();
                durations.push(start.elapsed());
                assert_eq!(commit.outcome, TransactOutcome::Written);
            }
            assert_eq!(load_from_path(path).compact, Some(false));
            durations.sort();
            durations[SAMPLES as usize / 2]
        }
        let (dir, path) = temp_state_dir("latency");
        let tmpfs_median = measure(&path);
        std::fs::remove_dir_all(&dir).ok();
        let local = std::env::current_dir()
            .unwrap()
            .join(format!(".gev-state-latency-{}", std::process::id()));
        std::fs::create_dir_all(&local).unwrap();
        let local_median = measure(&local.join("state.toml"));
        std::fs::remove_dir_all(&local).ok();
        eprintln!(
            "state transaction latency: median {tmpfs_median:?} (temp dir) / {local_median:?} (crate filesystem) over 51 full transactions each (fsync discipline on)"
        );
    }

    // ---------- same-slice two-process pin ----------
    //
    // Amendment 6 at the adopter level: two
    // processes concurrently changing *different
    // AI-slice fields* of the same state file —
    // one sets a model override, the other the
    // active provider — and both changes survive.
    // The harness mirrors the mechanism suite's:
    // this test binary re-executed with `--exact`,
    // an env var selecting the child role, a file
    // start gate instead of timing.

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
                    StateOp::SetAiModel {
                        provider: "P".to_string(),
                        model: format!("m{i}"),
                    }
                } else {
                    StateOp::SetAiProvider(Some(format!("prov{i}")))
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
        write_state(&path, "Default", false, false, &AiSlice::default());
        let spawn = |role: &str| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "state::tests::two_processes_disjoint_ai_slice_updates_both_survive",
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
            back.ai.model_for("P"),
            Some("m10"),
            "the model writer's final override survives"
        );
        assert_eq!(
            back.ai.provider.as_deref(),
            Some("prov10"),
            "the provider writer's final pick survives"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // ---------- A7a characterisation pins ----------
    //
    // The baselines the A7 extraction relies on,
    // pinned before anything moves (plan §8, A7a):
    // the state file's render bytes for a fully
    // stated file and an AI-only file, and the
    // cross-owner concurrency behaviour R1 requires
    // A7b to preserve. These pins describe CURRENT
    // behaviour; a later checkpoint that re-bases
    // one (render order only — semantics never)
    // must name it.

    #[test]
    fn a7a_fully_stated_state_file_render_bytes() {
        // Every known key stated at once: the
        // viewer triple, the AI pick, two model
        // overrides, two fallback definitions (one
        // Stored, carrying its auth lines; one Env,
        // keeping the legacy bytes), and one
        // selection-block record. The bytes below
        // are the single writer's canonical render —
        // the baseline A7b's two-owner split must
        // reproduce semantically, and byte-for-byte
        // wherever its pins are not re-based by name.
        let (dir, path) = temp_state_dir("a7a-full");
        let ops = [
            StateOp::SetPreset("Matrix".to_string()),
            StateOp::SetCompact(true),
            StateOp::SetComments(false),
            StateOp::SetAiProvider(Some("Vault".to_string())),
            StateOp::SetAiModel {
                provider: "Vault".to_string(),
                model: "vault/m2".to_string(),
            },
            StateOp::SetAiModel {
                provider: "Local".to_string(),
                model: "llama3.2".to_string(),
            },
            StateOp::SetAiProviders(vec![
                AddedProvider {
                    name: "Vault".to_string(),
                    base_url: "https://vault.example/v1".to_string(),
                    model: "vault/m1".to_string(),
                    api_key_env: String::new(),
                    auth: AuthMethod::Stored,
                    credential: "vault-main".to_string(),
                    unknown: Vec::new(),
                },
                AddedProvider {
                    name: "Local".to_string(),
                    base_url: "http://localhost:11434/v1".to_string(),
                    model: String::new(),
                    api_key_env: "LOCAL_KEY".to_string(),
                    auth: AuthMethod::Env,
                    credential: String::new(),
                    unknown: Vec::new(),
                },
            ]),
            StateOp::SetAiBlocked(vec![BlockedSelection {
                name: "Twin".to_string(),
                reason: "removed".to_string(),
            }]),
        ];
        transact_state(&path, &TransactOpts::default(), &ops).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "preset = \"Matrix\"\ncompact = true\ncomments = false\nai_provider = \"Vault\"\n\n[ai_models]\n\"Local\" = \"llama3.2\"\n\"Vault\" = \"vault/m2\"\n\n[[ai_providers]]\nname = \"Vault\"\nbase_url = \"https://vault.example/v1\"\napi_key_env = \"\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"vault/m1\"\n\n[[ai_providers]]\nname = \"Local\"\nbase_url = \"http://localhost:11434/v1\"\napi_key_env = \"LOCAL_KEY\"\nmodel = \"\"\n\n[[ai_blocked]]\nname = \"Twin\"\nreason = \"removed\"\n"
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
            StateOp::SetAiProvider(Some("Local".to_string())),
            StateOp::SetAiModel {
                provider: "Local".to_string(),
                model: "llama3.2".to_string(),
            },
            StateOp::SetAiProviders(vec![AddedProvider {
                name: "Local".to_string(),
                base_url: "http://localhost:11434/v1".to_string(),
                model: String::new(),
                api_key_env: "LOCAL_KEY".to_string(),
                auth: AuthMethod::Env,
                credential: String::new(),
                unknown: Vec::new(),
            }]),
            StateOp::SetAiBlocked(vec![BlockedSelection {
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

    #[test]
    fn a7a_two_processes_viewer_and_ai_writes_preserve_each_other_and_unknowns() {
        // R1's baseline, characterised before the
        // split: two processes writing DISJOINT
        // owner key sets to the same state.toml —
        // one the viewer triple, the other the AI
        // pick and a model override — through the
        // one transaction machinery, while the file
        // also carries an unknown top-level scalar,
        // an unknown top-level table, and an unknown
        // field nested inside an [[ai_providers]]
        // entry. Both writers' final values land,
        // and every unknown survives semantically.
        // (The same-slice companion pin is
        // `two_processes_disjoint_ai_slice_updates_both_survive`.)
        const TEST: &str =
            "a7a_two_processes_viewer_and_ai_writes_preserve_each_other_and_unknowns";
        if let Some((role, dir)) = child_spec(TEST) {
            let path = dir.join("state.toml");
            let gate = dir.join("go");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
            while !gate.exists() {
                assert!(std::time::Instant::now() < deadline, "gate never opened");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let opts = TransactOpts::new(std::time::Duration::from_secs(30));
            for i in 1..=10 {
                // Each branch's ops are built and
                // consumed inside the branch (the
                // provider/model strings are
                // per-iteration temporaries).
                let result = if role == "viewer" {
                    transact_state(
                        &path,
                        &opts,
                        &[
                            StateOp::SetCompact(i % 2 == 0),
                            StateOp::SetComments(true),
                        ],
                    )
                } else {
                    transact_state(
                        &path,
                        &opts,
                        &[
                            StateOp::SetAiProvider(Some(format!("prov{i}"))),
                            StateOp::SetAiModel {
                                provider: "P".to_string(),
                                model: format!("m{i}"),
                            },
                        ],
                    )
                };
                match result {
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("child {role} transaction {i} failed: {e}");
                        std::process::exit(3);
                    }
                }
            }
            std::process::exit(0);
        }
        let (dir, path) = temp_state_dir("a7a-twoproc");
        std::fs::write(
            &path,
            "preset = \"Default\"\ncompact = false\ncomments = false\nfuture_note = \"keep me\"\n\n[[ai_providers]]\nname = \"Solo\"\nbase_url = \"https://solo.example/v1\"\napi_key_env = \"\"\nmodel = \"solo/m\"\nx_future_field = \"hand-added\"\n\n[future_table]\nlevel = 3\n",
        )
        .unwrap();
        let spawn = |role: &str| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "state::tests::a7a_two_processes_viewer_and_ai_writes_preserve_each_other_and_unknowns",
                    "--test-threads=1",
                ])
                .env(CHILD_ENV, format!("{TEST}:{role}"))
                .env(CHILD_DIR_ENV, &dir)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        };
        let viewer_child = spawn("viewer");
        let ai_child = spawn("ai");
        std::fs::write(dir.join("go"), "").unwrap();
        for (child, role) in [(viewer_child, "viewer"), (ai_child, "ai")] {
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "child {role} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        // Both owners' final values landed.
        let back = load_from_path(&path);
        assert_eq!(back.compact, Some(true), "the viewer writer's final compact");
        assert_eq!(back.comments, Some(true), "the viewer writer's comments");
        assert_eq!(
            back.ai.provider.as_deref(),
            Some("prov10"),
            "the AI writer's final pick"
        );
        assert_eq!(back.ai.model_for("P"), Some("m10"));
        // And the unknowns — top-level scalar,
        // top-level table, and the field nested
        // inside the fallback entry — all survived
        // both writers, semantically.
        let text = std::fs::read_to_string(&path).unwrap();
        let value: toml::Value = toml::from_str(&text).unwrap();
        let table = value.as_table().unwrap();
        assert_eq!(table["future_note"], toml::Value::String("keep me".into()));
        assert_eq!(table["future_table"]["level"], toml::Value::Integer(3));
        let entry = &table["ai_providers"][0];
        assert_eq!(entry["name"], toml::Value::String("Solo".into()));
        assert_eq!(
            entry["x_future_field"],
            toml::Value::String("hand-added".into())
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

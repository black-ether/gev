//! The viewer's persisted state: the choices the last
//! run ended on, remembered for the next one.
//!
//! Beside `theme.toml` in gev's config directory
//! (`<home>/.config/gev/`, resolved exactly as the theme
//! file's home is — see `ai_engine::paths`) sits a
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
//! Since A7b the file has two logical owners:
//! this module owns the viewer keys (`preset`,
//! `compact`, `comments`) and `gev_ai::aistate`
//! owns the four AI keys; both write through the
//! one shared transaction machinery in
//! `gev_ai::statefile`, and each owner's op type
//! names only its own keys. Since A7d the AI
//! owner and the machinery live in the gev-ai
//! crate; this module's transaction type is the
//! viewer owner's own contents ([`ViewerState`]),
//! its parse and render its own (the per-owner
//! separation of plan §3.4), and the AI keys are
//! preserved unknowns to it — carried through
//! its rewrites verbatim, in their canonical
//! positions. The combined [`PersistedState`]
//! remains the whole-file read shape both
//! owners' callers load at startup.
//!
//! Persistence is write-through, not write-on-exit:
//! every change to the effective `(preset, compact,
//! comments)` triple is saved as it happens, so a killed terminal
//! leaves the file current.
//!
//! Since A6c-2 the writes go through the safe
//! persistence mechanism (`gev_ai::persist`):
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

use std::path::{Path, PathBuf};

use gev_ai::aistate::AiSlice;
use gev_ai::persist::TransactOpts;
use gev_ai::statefile::{self, OpApply, ParsedFile, StateContents};

pub use gev_ai::statefile::{StateCommit, StateError, StateTxError};

/// The viewer owner's committed transaction:
/// the shared commit shape over this owner's
/// contents.
pub type ViewerCommit = StateCommit<ViewerState>;

/// The viewer owner's contents: the three viewer
/// keys alone, the type this owner's transactions
/// apply its ops to and render from (A7d — the
/// per-owner separation; the AI keys are not
/// nameable here, and reach this type's renders
/// only as preserved unknowns).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ViewerState {
    /// The last run's active preset, as the plain
    /// name string the file stores (see
    /// [`PersistedState::preset`]).
    pub preset: Option<String>,
    /// The last run's compact mode.
    pub compact: Option<bool>,
    /// The last run's view: comments or structure.
    pub comments: Option<bool>,
    /// The repository bar's Show/Hide preference: `true`
    /// (the default when absent) shows the bar when
    /// repository information is available.
    pub repo_bar: Option<bool>,
    /// The AI panel chrome bar's Show/Hide preference: `true`
    /// (the default when absent) shows the panel chrome bar.
    pub chrome_bar: Option<bool>,
    /// Keyboard shortcut overrides (`[keybindings]` table), stored
    /// raw so unknown/malformed entries survive unrelated writes and
    /// startup never rewrites invalid configuration. The app boundary
    /// interprets and validates the entries for the effective keymap.
    pub keybindings: Option<toml::Value>,
}

impl StateContents for ViewerState {
    const KNOWN_KEYS: &'static [&'static str] =
        &["preset", "compact", "comments", "repo_bar", "chrome_bar", "keybindings"];

    fn parse_doc(doc: &toml::Value) -> Self {
        ViewerState {
            preset: doc
                .get("preset")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            compact: doc.get("compact").and_then(|v| v.as_bool()),
            comments: doc.get("comments").and_then(|v| v.as_bool()),
            repo_bar: doc.get("repo_bar").and_then(|v| v.as_bool()),
            chrome_bar: doc.get("chrome_bar").and_then(|v| v.as_bool()),
            keybindings: doc.get("keybindings").cloned(),
        }
    }

    /// Render the file from the viewer owner's
    /// view: the viewer triple first, then the
    /// preserved `ai_provider` scalar in its
    /// canonical position, the remaining
    /// preserved scalars, and the preserved AI
    /// table sections in their canonical order
    /// before any other preserved tables — the
    /// historical writer's byte layout, produced
    /// from this owner's side of the split (A7d).
    /// The preserved sections are re-rendered in
    /// the serializer's formatting, not their
    /// original one (the unknown-preservation
    /// limitation, now applying across owners).
    fn render(&self, file: &ParsedFile<Self>) -> String {
        let mut text = String::new();
        if let Some(preset) = &self.preset {
            text.push_str(&format!(
                "preset = {}\n",
                statefile::basic_string(preset)
            ));
        }
        if let Some(compact) = self.compact {
            text.push_str(&format!("compact = {compact}\n"));
        }
        if let Some(comments) = self.comments {
            text.push_str(&format!("comments = {comments}\n"));
        }
        if let Some(repo_bar) = self.repo_bar {
            text.push_str(&format!("repo_bar = {repo_bar}\n"));
        }
        if let Some(chrome_bar) = self.chrome_bar {
            text.push_str(&format!("chrome_bar = {chrome_bar}\n"));
        }
        if let Some(value) = file.unknown_scalar("ai_provider") {
            text.push_str(&statefile::render_entry("ai_provider", value));
        }
        text.push_str(&statefile::render_fragment(
            &file.unknown_scalars_except(&["ai_provider"]),
        ));
        if let Some(value) = &self.keybindings {
            text.push('\n');
            text.push_str(&statefile::render_entry("keybindings", value));
        }
        for key in ["ai_models", "ai_providers", "ai_blocked"] {
            if let Some(value) = file.unknown_table(key) {
                text.push('\n');
                text.push_str(&statefile::render_entry(key, value));
            }
        }
        for entry in &file.unknown_tables_except(&["ai_models", "ai_providers", "ai_blocked"]) {
            text.push('\n');
            text.push_str(&statefile::render_fragment(std::slice::from_ref(entry)));
        }
        text
    }
}

/// The remembered choices, each field optional: a field
/// the file does not (validly) state falls back to the
/// ordinary startup rules, independently of its sibling.
#[derive(Debug, Clone, PartialEq, Default)]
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
    /// The repository bar's Show/Hide preference (`None` =
    /// absent/unknown; the editor defaults it to shown).
    pub repo_bar: Option<bool>,
    /// The AI panel chrome bar's Show/Hide preference (`None` =
    /// absent/unknown; the editor defaults it to shown).
    pub chrome_bar: Option<bool>,
    /// Raw `[keybindings]` table from the state file (validated and
    /// interpreted at the app boundary; never rewritten on startup).
    pub keybindings: Option<toml::Value>,
    /// The AI panel's remembered choices (provider and
    /// model picks, panel-added providers). Only NAMES
    /// live here — provider names, model ids, and the
    /// NAMES of key environment variables; a key itself
    /// is never state.
    pub ai: AiSlice,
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
    gev_ai::paths::state_path_with(&|name| std::env::var_os(name))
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
/// some `PersistedState` (a document that does not
/// parse as TOML at all yields the wholly empty
/// state).
fn parse(text: &str) -> PersistedState {
    match toml::from_str::<toml::Value>(text) {
        Ok(doc) => parse_doc(&doc),
        Err(_) => PersistedState::default(),
    }
}

/// The typed state of a parsed state document: the
/// per-field tolerant read — a field that is missing
/// or wrong-typed is ignored while its valid sibling
/// still applies. The viewer fields are this owner's
/// read ([`ViewerState::parse_doc`]); the AI slice
/// is the AI owner's read
/// (`gev_ai::aistate::parse_ai_value`) over the same
/// document.
fn parse_doc(doc: &toml::Value) -> PersistedState {
    let viewer = ViewerState::parse_doc(doc);
    PersistedState {
        preset: viewer.preset,
        compact: viewer.compact,
        comments: viewer.comments,
        repo_bar: viewer.repo_bar,
        chrome_bar: viewer.chrome_bar,
        keybindings: viewer.keybindings,
        ai: gev_ai::aistate::parse_ai_value(doc),
    }
}

/// One field-level change to the viewer state: the
/// unit a viewer-owner state transaction applies to
/// the freshly re-read contents (amendment 2 — a
/// transaction is a delta against the fresh file,
/// never a re-serialization of a held copy, so
/// concurrent changes to *other* fields survive).
/// These are the only ops the viewer owner can
/// emit — the AI keys are not nameable here (A7b);
/// they belong to `gev_ai::aistate::AiStateOp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateOp {
    SetPreset(String),
    SetCompact(bool),
    SetComments(bool),
    SetRepoBar(bool),
    SetChromeBar(bool),
    /// Set one keyboard-override entry (`<action>@<slot> = chord`),
    /// preserving every other entry in the raw table.
    SetKeybinding { key: String, value: String },
    /// Remove one keyboard-override entry (individual restore).
    RemoveKeybinding { key: String },
    /// Remove all keyboard overrides (restore all defaults) without
    /// touching any other state field.
    ClearKeybindings,
}

impl StateOp {
    fn apply(&self, state: &mut ViewerState) {
        match self {
            StateOp::SetPreset(preset) => state.preset = Some(preset.clone()),
            StateOp::SetCompact(value) => state.compact = Some(*value),
            StateOp::SetComments(value) => state.comments = Some(*value),
            StateOp::SetRepoBar(value) => state.repo_bar = Some(*value),
            StateOp::SetChromeBar(value) => state.chrome_bar = Some(*value),
            StateOp::SetKeybinding { key, value } => {
                let mut table = match state.keybindings.take() {
                    Some(toml::Value::Table(t)) => t,
                    _ => toml::map::Map::new(),
                };
                table.insert(key.clone(), toml::Value::String(value.clone()));
                state.keybindings = Some(toml::Value::Table(table));
            }
            StateOp::RemoveKeybinding { key } => {
                if let Some(toml::Value::Table(t)) = &mut state.keybindings {
                    t.remove(key);
                    if t.is_empty() {
                        state.keybindings = None;
                    }
                }
            }
            StateOp::ClearKeybindings => state.keybindings = None,
        }
    }
}

impl OpApply<ViewerState> for StateOp {
    fn apply(&self, state: &mut ViewerState) {
        self.apply(state);
    }
}

/// Run one viewer-owner state transaction: apply
/// `ops`, in order, to the state file at `path`
/// through the shared transaction machinery
/// (`gev_ai::statefile`) — the same lock,
/// fresh-read, corruption recovery and
/// unknown-field preservation the AI owner writes
/// through; the ops name viewer keys only, so the
/// AI keys and every unknown field are carried
/// through untouched.
pub fn transact_state(
    path: &Path,
    opts: &TransactOpts,
    ops: &[StateOp],
) -> Result<ViewerCommit, StateError> {
    statefile::transact_ops(path, opts, ops)
}

// Test-only count of state transactions on this
// thread (the per-action transaction measurement
// in the app tests), kept on the state path the
// app tests already use; the counter itself lives
// with the shared machinery both owners write
// through, so it counts every owner's transactions.
#[cfg(test)]
pub fn transact_count() -> u64 {
    gev_ai::statefile::transact_count()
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

    use gev_ai::client::AuthMethod;
    use gev_ai::persist::TransactOutcome;
    use gev_ai::aistate::{AddedProvider, AiSlice, BlockedSelection};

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
    fn a7b_preset_string_round_trips_verbatim_through_a_transaction() {
        // The A7b string seam, end to end: a stored
        // preset name no current build knows is
        // carried by this layer as the plain string
        // it is — a viewer transaction over the file
        // re-renders it verbatim (the writer escapes
        // the carried string; it does not resolve
        // it), and the load reads it back as-is for
        // the app boundary to convert or ignore.
        let (dir, path) = temp_state_dir("a7b-preset-string");
        std::fs::write(&path, "preset = \"Nope\"\ncompact = false\n").unwrap();
        transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("preset = \"Nope\"\n"), "{text}");
        assert_eq!(load_from_path(&path).preset, Some("Nope".to_string()));
        std::fs::remove_dir_all(&dir).ok();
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
                repo_bar: None,
                chrome_bar: None,
                keybindings: None,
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
                repo_bar: None,
                chrome_bar: None,
                keybindings: None,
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
    /// tests). Since A7b the ops go through the
    /// two owners in turn: the viewer triple
    /// through this module's transaction, the AI
    /// slice through `gev_ai::aistate`'s — the
    /// shared machinery renders the same canonical
    /// bytes either way.
    fn write_state(path: &Path, preset: &str, compact: bool, comments: bool, ai: &AiSlice) {
        transact_state(
            path,
            &TransactOpts::default(),
            &[
                StateOp::SetPreset(preset.to_string()),
                StateOp::SetCompact(compact),
                StateOp::SetComments(comments),
            ],
        )
        .unwrap();
        let mut ai_ops = vec![
            gev_ai::aistate::AiStateOp::SetAiProvider(ai.provider.clone()),
            gev_ai::aistate::AiStateOp::SetAiProviders(ai.providers.clone()),
        ];
        for (provider, model) in &ai.models {
            ai_ops.push(gev_ai::aistate::AiStateOp::SetAiModel {
                provider: provider.clone(),
                model: model.clone(),
            });
        }
        if !ai.blocked.is_empty() {
            ai_ops.push(gev_ai::aistate::AiStateOp::SetAiBlocked(ai.blocked.clone()));
        }
        gev_ai::aistate::transact_state(path, &TransactOpts::default(), &ai_ops).unwrap();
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
                repo_bar: None,
                chrome_bar: None,
                keybindings: None,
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
            gev_ai::aistate::AiStateOp::SetAiProvider(Some("OpenRouter".to_string())),
            gev_ai::aistate::AiStateOp::SetAiModel {
                provider: "Local".to_string(),
                model: "llama3.2".to_string(),
            },
        ];
        gev_ai::aistate::transact_state(&path, &TransactOpts::default(), &ops).unwrap();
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
        // A7b re-run: the one mixed op list is now
        // two transactions, one per owner — the
        // viewer triple through this module, the AI
        // slice through `gev_ai::aistate`. The shared
        // machinery renders the same canonical
        // bytes, so the byte assertion below stands
        // exactly as pinned at A7a (no re-base).
        transact_state(
            &path,
            &TransactOpts::default(),
            &[
                StateOp::SetPreset("Matrix".to_string()),
                StateOp::SetCompact(true),
                StateOp::SetComments(false),
            ],
        )
        .unwrap();
        gev_ai::aistate::transact_state(
            &path,
            &TransactOpts::default(),
            &[
                gev_ai::aistate::AiStateOp::SetAiProvider(Some("Vault".to_string())),
                gev_ai::aistate::AiStateOp::SetAiModel {
                    provider: "Vault".to_string(),
                    model: "vault/m2".to_string(),
                },
                gev_ai::aistate::AiStateOp::SetAiModel {
                    provider: "Local".to_string(),
                    model: "llama3.2".to_string(),
                },
                gev_ai::aistate::AiStateOp::SetAiProviders(vec![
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
                gev_ai::aistate::AiStateOp::SetAiBlocked(vec![BlockedSelection {
                    name: "Twin".to_string(),
                    reason: "removed".to_string(),
                }]),
            ],
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "preset = \"Matrix\"\ncompact = true\ncomments = false\nai_provider = \"Vault\"\n\n[ai_models]\n\"Local\" = \"llama3.2\"\n\"Vault\" = \"vault/m2\"\n\n[[ai_providers]]\nname = \"Vault\"\nbase_url = \"https://vault.example/v1\"\napi_key_env = \"\"\nauth = \"stored\"\ncredential = \"vault-main\"\nmodel = \"vault/m1\"\n\n[[ai_providers]]\nname = \"Local\"\nbase_url = \"http://localhost:11434/v1\"\napi_key_env = \"LOCAL_KEY\"\nmodel = \"\"\n\n[[ai_blocked]]\nname = \"Twin\"\nreason = \"removed\"\n"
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
                // A7b re-run against the two ACTUAL
                // separated owners: the viewer child
                // writes only through this module's
                // transaction (viewer ops), the AI
                // child only through
                // `gev_ai::aistate`'s (AI ops) — not
                // merely the original single-module
                // transaction path.
                // The two owners' commits carry
                // different contents types (A7d), so
                // each branch folds its result to the
                // shared error shape before the
                // common match below.
                let result: Result<(), StateError> = if role == "viewer" {
                    transact_state(
                        &path,
                        &opts,
                        &[
                            StateOp::SetCompact(i % 2 == 0),
                            StateOp::SetComments(true),
                        ],
                    )
                    .map(|_| ())
                } else {
                    gev_ai::aistate::transact_state(
                        &path,
                        &opts,
                        &[
                            gev_ai::aistate::AiStateOp::SetAiProvider(Some(format!(
                                "prov{i}"
                            ))),
                            gev_ai::aistate::AiStateOp::SetAiModel {
                                provider: "P".to_string(),
                                model: format!("m{i}"),
                            },
                        ],
                    )
                    .map(|_| ())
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
    #[test]
    fn keybinding_ops_round_trip_preserve_other_fields_and_raw_invalid_values() {
        let (dir, path) = temp_state_dir("keybindings");
        std::fs::write(
            &path,
            "preset = \"Matrix\"\nai_provider = \"Alpha\"\nfuture_note = \"keep\"\n",
        )
        .unwrap();
        let ops = [
            StateOp::SetCompact(true),
            StateOp::SetKeybinding {
                key: "view.quit@q".into(),
                value: "x".into(),
            },
            StateOp::SetKeybinding {
                key: "view.cycle_theme@t".into(),
                value: "z".into(),
            },
        ];
        transact_state(&path, &TransactOpts::default(), &ops).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[keybindings]"), "{text}");
        assert!(text.contains("\"view.quit@q\" = \"x\""), "{text}");
        assert!(text.contains("preset = \"Matrix\""), "{text}");
        assert!(text.contains("compact = true"), "{text}");
        assert!(text.contains("future_note = \"keep\""), "{text}");
        // Removing one entry leaves the sibling and unrelated fields.
        transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::RemoveKeybinding {
                key: "view.quit@q".into(),
            }],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("view.quit@q"), "{text}");
        assert!(text.contains("\"view.cycle_theme@t\" = \"z\""), "{text}");
        // Clearing removes only the keybindings table.
        transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::ClearKeybindings],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("[keybindings]"), "{text}");
        assert!(text.contains("preset = \"Matrix\""), "{text}");
        assert!(text.contains("compact = true"), "{text}");
        assert!(text.contains("future_note = \"keep\""), "{text}");
        // A malformed raw keybindings value is preserved across
        // unrelated writes rather than silently rewritten.
        std::fs::write(&path, "preset = \"Matrix\"\nkeybindings = \"bad\"\n").unwrap();
        transact_state(
            &path,
            &TransactOpts::default(),
            &[StateOp::SetCompact(true)],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("keybindings = \"bad\""), "{text}");
        assert!(text.contains("preset = \"Matrix\""), "{text}");
        assert!(text.contains("compact = true"), "{text}");
        std::fs::remove_dir_all(&dir).ok();
    }

}

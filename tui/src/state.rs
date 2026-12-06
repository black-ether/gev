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
//! leaves the file current. It is also best-effort end
//! to end — a state file that cannot be read is treated
//! as absent, one that cannot be written is silently
//! not written, and nothing here ever panics, badges,
//! or blocks the UI.
//!
//! Reading is per-field tolerant: a field that is
//! missing, wrong-typed, or (for `preset`) names no
//! known preset is ignored while its valid sibling
//! still applies; only a file that does not parse as
//! TOML at all yields the wholly empty state. The
//! startup precedence that consumes this state — stored
//! values first, the ordinary rules as fallback, an
//! explicit `--compact` flag above both — lives in
//! `app::Model::attach_state`; `--dump` runs never
//! reach it and neither read nor write this file.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::theme::{self, PresetId};

/// The remembered choices, each field optional: a field
/// the file does not (validly) state falls back to the
/// ordinary startup rules, independently of its sibling.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PersistedState {
    /// The last run's active preset.
    pub preset: Option<PresetId>,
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
/// yet): the same four fields an `ai.toml`
/// `[[providers]]` entry carries.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AddedProvider {
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub api_key_env: String,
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
}

impl AiSlice {
    /// Nothing remembered: the writer then emits
    /// exactly the pre-AI three-line state file.
    pub fn is_empty(&self) -> bool {
        self.provider.is_none() && self.models.is_empty() && self.providers.is_empty()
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
}

/// Load the persisted state from its default location
/// (beside the theme file). No resolvable home, no
/// file, or an unreadable/corrupt file all yield the
/// empty state — absence is the ordinary case, never
/// an error.
pub fn load() -> PersistedState {
    match theme::state_path() {
        Some(path) => load_from_path(&path),
        None => PersistedState::default(),
    }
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
        preset: raw
            .preset
            .as_ref()
            .and_then(|v| v.as_str())
            .and_then(PresetId::from_name),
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
        },
    }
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
/// name and endpoint only; the other two fields default
/// to empty (unchosen model, keyless).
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
            let name = field("name");
            let base_url = field("base_url");
            if name.is_empty() || base_url.is_empty() {
                return None;
            }
            Some(AddedProvider {
                name,
                base_url,
                model: field("model"),
                api_key_env: field("api_key_env"),
            })
        })
        .collect()
}

/// Write the effective triple to the state file at its
/// default location. Best-effort like everything here:
/// an unresolvable home simply means nothing persists.
pub fn save(preset: PresetId, compact: bool, comments: bool) {
    if let Some(path) = theme::state_path() {
        save_to_path(&path, preset, compact, comments);
    }
}

/// Write the effective triple to an explicit path,
/// creating the config directory when needed. The file
/// is machine-owned, so it is overwritten wholesale —
/// and every failure is swallowed: persistence must
/// never interrupt viewing.
pub fn save_to_path(path: &Path, preset: PresetId, compact: bool, comments: bool) {
    save_full(path, preset, compact, comments, &AiSlice::default());
}

/// Write the whole state — the view triple plus the AI
/// slice — to an explicit path. With an empty AI slice
/// the output is exactly the historical three lines, so
/// a run that never touches the AI panel leaves the
/// file byte-identical to what it has always been.
pub fn save_full(
    path: &Path,
    preset: PresetId,
    compact: bool,
    comments: bool,
    ai: &AiSlice,
) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut text = format!(
        "preset = \"{}\"\ncompact = {}\ncomments = {}\n",
        preset.name(),
        compact,
        comments
    );
    if !ai.is_empty() {
        if let Some(provider) = &ai.provider {
            text.push_str(&format!("ai_provider = {}\n", basic_string(provider)));
        }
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
            text.push_str(&format!(
                "\n[[ai_providers]]\nname = {}\nbase_url = {}\napi_key_env = {}\nmodel = {}\n",
                basic_string(&provider.name),
                basic_string(&provider.base_url),
                basic_string(&provider.api_key_env),
                basic_string(&provider.model),
            ));
        }
    }
    let _ = std::fs::write(path, text);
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
    theme::state_path()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_reads_both_fields() {
        let state = parse("preset = \"Matrix\"\ncompact = true\n");
        assert_eq!(state.preset, Some(PresetId::Matrix));
        assert_eq!(state.compact, Some(true));
        assert_eq!(state.comments, None);
        let state = parse("preset = \"Custom\"\ncompact = false\n");
        assert_eq!(state.preset, Some(PresetId::Custom));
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
        assert_eq!(state.preset, Some(PresetId::Matrix));
        assert_eq!(state.comments, None);
    }

    #[test]
    fn parse_applies_a_lone_field_and_defaults_the_other() {
        let state = parse("compact = true\n");
        assert_eq!(state.preset, None);
        assert_eq!(state.compact, Some(true));
        let state = parse("preset = \"Bare\"\n");
        assert_eq!(state.preset, Some(PresetId::Bare));
        assert_eq!(state.compact, None);
        // Unrelated keys are simply not state.
        let state = parse("something_else = 3\n");
        assert_eq!(state, PersistedState::default());
    }

    #[test]
    fn parse_ignores_an_unknown_preset_name_but_keeps_compact() {
        let state = parse("preset = \"Nope\"\ncompact = true\n");
        assert_eq!(state.preset, None);
        assert_eq!(state.compact, Some(true));
    }

    #[test]
    fn parse_ignores_wrong_typed_fields_per_field() {
        let state = parse("preset = 3\ncompact = true\n");
        assert_eq!(state.preset, None);
        assert_eq!(state.compact, Some(true));
        let state = parse("preset = \"Matrix\"\ncompact = \"yes\"\n");
        assert_eq!(state.preset, Some(PresetId::Matrix));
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
        let dir = std::env::temp_dir().join(format!("gev-state-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // A nested path: save creates the config
        // directory itself.
        let path = dir.join(".config").join("gev").join("state.toml");
        save_to_path(&path, PresetId::Matrix, true, true);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "preset = \"Matrix\"\ncompact = true\ncomments = true\n"
        );
        assert_eq!(
            load_from_path(&path),
            PersistedState {
                preset: Some(PresetId::Matrix),
                compact: Some(true),
                comments: Some(true),
                ai: AiSlice::default(),
            }
        );
        // A second save overwrites wholesale.
        save_to_path(&path, PresetId::Default, false, false);
        assert_eq!(
            load_from_path(&path),
            PersistedState {
                preset: Some(PresetId::Default),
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
        assert_eq!(state.preset, Some(PresetId::Matrix));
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

    #[test]
    fn save_full_with_an_empty_ai_slice_is_the_historical_format() {
        let dir = std::env::temp_dir().join(format!("gev-state-ai0-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("state.toml");
        save_full(&path, PresetId::Default, false, false, &AiSlice::default());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "preset = \"Default\"\ncompact = false\ncomments = false\n"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_full_round_trips_the_ai_slice() {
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
        });
        save_full(&path, PresetId::Bare, true, false, &ai);
        let back = load_from_path(&path);
        assert_eq!(back.preset, Some(PresetId::Bare));
        ai.models.sort();
        assert_eq!(back.ai, ai, "the slice round-trips (models canonicalised sorted)");
        assert_eq!(back.ai.model_for("Local"), Some("llama3.2"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a6a_save_full_preserves_the_view_triple_across_ai_slice_writes() {
        // A6a characterization: the state file is
        // written wholesale by `save_full`, so an
        // AI-slice change rewritten through the same
        // writer must carry the view triple through
        // untouched — and the whole state (triple +
        // slice) must round-trip exactly at each step.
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
        });
        save_full(&path, PresetId::Matrix, true, true, &ai);
        let mut expected_ai = ai.clone();
        expected_ai.models.sort();
        assert_eq!(
            load_from_path(&path),
            PersistedState {
                preset: Some(PresetId::Matrix),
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
        let mut ai2 = ai.clone();
        ai2.provider = Some("OpenRouter".to_string());
        ai2.set_model("Local", "llama3.2");
        save_full(&path, PresetId::Matrix, true, true, &ai2);
        let back = load_from_path(&path);
        assert_eq!(back.preset, Some(PresetId::Matrix));
        assert_eq!(back.compact, Some(true));
        assert_eq!(back.comments, Some(true));
        let mut expected_ai2 = ai2.clone();
        expected_ai2.models.sort();
        assert_eq!(back.ai, expected_ai2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a6a_save_full_round_trips_ai_strings_that_need_escaping() {
        // A6a characterization: the writer escapes
        // the AI slice's strings as TOML basic
        // strings; values carrying quotes, backslashes
        // and non-ASCII text must come back verbatim —
        // provider/model names are user-typed and the
        // management surface will lean on this
        // round-trip.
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
        });
        save_full(&path, PresetId::Default, false, false, &ai);
        let back = load_from_path(&path);
        let mut expected = ai.clone();
        expected.models.sort();
        assert_eq!(back.ai, expected);
        assert_eq!(back.ai.model_for("We \"ird\" \\ Name"), Some("vendor\\x"));
        std::fs::remove_dir_all(&dir).ok();
    }
}

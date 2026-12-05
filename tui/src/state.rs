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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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
}

/// The state file's raw shape: both fields as untyped
/// values, so one field's bad type cannot take the
/// other down with it (the wholly-unparseable case is
/// caught one level up, by the TOML parse itself).
#[derive(Deserialize)]
struct RawState {
    preset: Option<toml::Value>,
    compact: Option<toml::Value>,
    comments: Option<toml::Value>,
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
    }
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
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = format!(
        "preset = \"{}\"\ncompact = {}\ncomments = {}\n",
        preset.name(),
        compact,
        comments
    );
    let _ = std::fs::write(path, text);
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
            }
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

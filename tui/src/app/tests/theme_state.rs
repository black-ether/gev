use super::*;
use crate::ai;
use crate::model::RowKind;
use crate::state::PersistedState;

#[test]
fn unknown_language_file_shows_badge() {
    let model = Model::new(loaded_for("probe.zzz", "hello\nworld\n"));
    assert_eq!(
        model.rows[0].text,
        "probe.zzz  [unknown language: generic outline]"
    );
}

#[test]
fn invalid_theme_file_badges_header_and_keeps_defaults() {
    let loaded_theme = crate::theme::load_from_str(
        "not [valid toml",
        Some(std::path::PathBuf::from("/tmp/theme.toml")),
    );
    let model = Model::with_theme(loaded_for("sample.rs", "fn main() {\n}\n"), loaded_theme);
    assert!(model.theme_invalid);
    assert_eq!(model.theme, crate::theme::Theme::built_in());
    assert_eq!(
        model.rows[0].text,
        "sample.rs  [theme: invalid, using defaults]"
    );
}

#[test]
fn t_key_cycles_presets_and_names_each_in_the_status() {
    use crate::theme::PresetId;
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    assert_eq!(m.theme_set.active(), PresetId::Default);
    assert_eq!(m.theme, crate::theme::Theme::built_in());
    // No theme file: Custom is skipped, the cycle is
    // Default -> Midnight -> Contrast -> Bare -> Matrix
    // -> Default.
    for (name, preset) in [
        ("Midnight", PresetId::Midnight),
        ("Contrast", PresetId::Contrast),
        ("Bare", PresetId::Bare),
        ("Matrix", PresetId::Matrix),
        ("Default", PresetId::Default),
    ] {
        press(&mut m, KeyCode::Char('t'));
        assert_eq!(m.theme_set.active(), preset);
        assert_eq!(m.status.as_deref(), Some(format!("theme: {name}").as_str()));
        assert_eq!(m.theme, preset.builtin_theme().unwrap());
        assert!(!m.theme_invalid);
    }
    // Bare is the pre-chrome look: no frame.
    press(&mut m, KeyCode::Char('t'));
    press(&mut m, KeyCode::Char('t'));
    press(&mut m, KeyCode::Char('t'));
    assert_eq!(m.theme_set.active(), PresetId::Bare);
    assert!(!m.framed());
}

#[test]
fn t_key_from_a_file_backed_custom_wraps_to_default() {
    use crate::theme::PresetId;
    let loaded_theme = crate::theme::load_from_str(
        "[highlight]\nkeyword = \"green\"\n",
        Some(std::path::PathBuf::from("/tmp/theme.toml")),
    );
    let file_theme = loaded_theme.theme.clone();
    let mut m = Model::with_theme(loaded_for("sample.rs", "fn main() {\n}\n"), loaded_theme);
    // Startup: the file makes Custom the active preset.
    assert_eq!(m.theme_set.active(), PresetId::Custom);
    assert_eq!(m.theme, file_theme);
    // Custom is last in the order, so `t` wraps to
    // Default — and the file's green keyword goes away.
    press(&mut m, KeyCode::Char('t'));
    assert_eq!(m.theme_set.active(), PresetId::Default);
    assert_eq!(m.theme, crate::theme::Theme::built_in());
    assert_eq!(m.status.as_deref(), Some("theme: Default"));
    // All the way around, Custom lands on the file again.
    for _ in 0..5 {
        press(&mut m, KeyCode::Char('t'));
    }
    assert_eq!(m.theme_set.active(), PresetId::Custom);
    assert_eq!(m.theme, file_theme);
}

#[test]
fn t_in_edit_mode_types_the_letter_instead_of_switching() {
    use crate::theme::PresetId;
    let (mut m, _target, dir) = create_model("theme-t", "draft.rs");
    assert!(m.edit.is_some(), "a create session opens in edit mode");
    press(&mut m, KeyCode::Char('t'));
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "t");
    assert_eq!(m.theme_set.active(), PresetId::Default);
    assert_ne!(m.status.as_deref(), Some("theme: Midnight"));
    std::fs::remove_dir_all(&dir).ok();
}

/// A temp dir holding (once written) a theme file for
/// the live-reload tests; returns (dir, theme path).
fn theme_watch_home(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "gev-theme-watch-{}-{}",
        tag,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("theme.toml");
    (dir, path)
}

fn model_on_theme_file(path: &std::path::Path) -> Model {
    let loaded_theme = crate::theme::load_from_path(path);
    Model::with_theme(loaded_for("sample.rs", "fn main() {\n}\n"), loaded_theme)
}

#[test]
fn poll_wait_is_the_theme_tick_when_idle() {
    let m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    assert_eq!(m.poll_wait(), std::time::Duration::from_millis(500));
}

#[test]
fn live_reload_applies_a_valid_edit_while_on_custom() {
    use crate::theme::PresetId;
    let (dir, path) = theme_watch_home("valid-edit");
    std::fs::write(&path, "[highlight]\nkeyword = \"green\"\n").unwrap();
    let mut m = model_on_theme_file(&path);
    assert_eq!(m.theme_set.active(), PresetId::Custom);
    // A no-change poll is a no-op.
    m.poll_theme_file();
    assert_eq!(m.status, None);
    // Rewrite with different content (and length, so
    // the signature moves even on a coarse-mtime fs).
    std::fs::write(
        &path,
        "[highlight]\nkeyword = \"light-magenta\"\nstring = \"gray\"\n",
    )
    .unwrap();
    m.poll_theme_file();
    assert!(!m.theme_invalid);
    assert_eq!(
        m.theme.style(crate::highlight::Group::Keyword),
        ratatui::style::Style::default().fg(ratatui::style::Color::LightMagenta)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn live_reload_invalid_edit_keeps_last_good_then_recovers() {
    let (dir, path) = theme_watch_home("invalid-edit");
    std::fs::write(&path, "[ui]\naccent = \"red\"\n").unwrap();
    let mut m = model_on_theme_file(&path);
    let good_theme = m.theme.clone();
    assert!(!m.theme_invalid);
    // Break the file: the last good look stays, the
    // badge appears.
    std::fs::write(&path, "not [valid toml at all, nope").unwrap();
    m.poll_theme_file();
    assert!(m.theme_invalid);
    assert_eq!(m.theme, good_theme);
    assert!(m.header.contains("[theme: invalid, using defaults]"));
    // Fix it with a different look: the badge clears
    // and the new look applies.
    std::fs::write(&path, "[ui]\naccent = \"green\"\nborder = \"plain\"\n").unwrap();
    m.poll_theme_file();
    assert!(!m.theme_invalid);
    assert!(!m.header.contains("[theme: invalid"));
    assert_eq!(m.theme.ui().accent, ratatui::style::Color::Green);
    assert_eq!(m.theme.ui().border, crate::theme::BorderStyle::Plain);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn live_reload_deletion_keeps_the_look() {
    use crate::theme::PresetId;
    let (dir, path) = theme_watch_home("deletion");
    std::fs::write(&path, "[ui]\naccent = \"red\"\n").unwrap();
    let mut m = model_on_theme_file(&path);
    let good_theme = m.theme.clone();
    std::fs::remove_file(&path).unwrap();
    m.poll_theme_file();
    assert_eq!(m.theme, good_theme);
    assert!(!m.theme_invalid);
    assert_eq!(m.theme_set.active(), PresetId::Custom);
    assert!(m.theme_set.custom_available());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn live_reload_is_silent_on_a_builtin_preset() {
    use crate::theme::PresetId;
    let (dir, path) = theme_watch_home("silent");
    std::fs::write(&path, "[highlight]\nkeyword = \"green\"\n").unwrap();
    let mut m = model_on_theme_file(&path);
    press(&mut m, KeyCode::Char('t')); // Custom -> Default
    assert_eq!(m.theme_set.active(), PresetId::Default);
    std::fs::write(&path, "[highlight]\nkeyword = \"red\"\nstring = \"gray\"\n").unwrap();
    m.poll_theme_file();
    // Nothing visible moved…
    assert_eq!(m.theme, crate::theme::Theme::built_in());
    // …but cycling around to Custom lands on the
    // fresh file.
    for _ in 0..5 {
        press(&mut m, KeyCode::Char('t'));
    }
    assert_eq!(m.theme_set.active(), PresetId::Custom);
    assert_eq!(
        m.theme.style(crate::highlight::Group::Keyword),
        ratatui::style::Style::default().fg(ratatui::style::Color::Red)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn live_reload_file_appearing_joins_the_cycle() {
    use crate::theme::PresetId;
    let (dir, path) = theme_watch_home("appearing");
    // No file at startup: Default, Custom unavailable.
    let mut m = model_on_theme_file(&path);
    assert_eq!(m.theme_set.active(), PresetId::Default);
    assert!(!m.theme_set.custom_available());
    std::fs::write(&path, "[highlight]\nkeyword = \"green\"\n").unwrap();
    m.poll_theme_file();
    assert!(m.theme_set.custom_available());
    assert_eq!(m.theme_set.active(), PresetId::Default);
    assert_eq!(m.theme, crate::theme::Theme::built_in());
    for _ in 0..5 {
        press(&mut m, KeyCode::Char('t'));
    }
    assert_eq!(m.theme_set.active(), PresetId::Custom);
    assert_eq!(
        m.theme.style(crate::highlight::Group::Keyword),
        ratatui::style::Style::default().fg(ratatui::style::Color::Green)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn attach_with_no_stored_state_changes_and_writes_nothing() {
    let (dir, path) = state_home("fresh");
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    // The startup rules stand, and a no-change run
    // leaves no state file behind.
    assert_eq!(m.theme_set.active(), PresetId::Default);
    assert!(!m.compact);
    assert!(!path.exists());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn compact_toggle_persists_and_the_next_run_restores_it() {
    let (dir, path) = state_home("compact");
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    assert!(!path.exists(), "attaching alone writes nothing");
    press(&mut m, KeyCode::Char('c'));
    assert!(m.compact);
    // Write-through: the file already holds the new
    // pair, before any exit.
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "preset = \"Default\"\ncompact = true\ncomments = false\n"
    );
    // The next startup restores the stored choice.
    let stored = crate::state::load_from_path(&path);
    let mut m2 = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m2.attach_state(Some(path.clone()), stored, false);
    assert!(m2.compact);
    assert_eq!(m2.theme_set.active(), PresetId::Default);
    std::fs::remove_dir_all(&dir).ok();
}

/// A7f.1 fold-artefact regression (the A7F probe 1,
/// landed permanently): process B adds a fallback
/// provider on disk; A lands an unrelated pick. The
/// pre-fix wholesale fold adopted B's list into
/// `known` while A's working list stayed stale, and
/// the next flush derived a `SetAiProviders` nobody
/// authored and deleted Y. Per-op adoption: the
/// pick commit acknowledges only the pick, so no
/// such diff can be derived.
#[test]
fn a7f1_foreign_fallback_provider_survives_an_unrelated_pick_and_exit_flush() {
    let (dir, path) = state_home("a7f1-providers");
    let entry = |name: &str| {
        format!(
            "\n[[ai_providers]]\nname = \"{name}\"\nbase_url = \"http://localhost:9/v1\"\napi_key_env = \"\"\nmodel = \"\"\n"
        )
    };
    std::fs::write(&path, entry("X")).unwrap();
    let stored = crate::state::load_from_path(&path);
    assert_eq!(stored.ai.providers.len(), 1);
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), stored, false);
    // Process B adds fallback provider Y on disk.
    std::fs::write(&path, format!("{}{}", entry("X"), entry("Y"))).unwrap();
    // A lands a preference change (the pick) through
    // the ordinary persist path: the transaction
    // applies to the fresh file, so B's provider
    // survives the landing itself.
    m.state_ai.provider = Some("X".to_string());
    m.persist_state();
    let after_pick = std::fs::read_to_string(&path).unwrap();
    assert!(
        after_pick.contains("\"Y\""),
        "B's provider survives A's pick:\n{after_pick}"
    );
    // The fold adopted ONLY the pick: the known
    // providers list is still this process's
    // attach-time list (known is a per-field
    // reconciliation basis, not a disk snapshot).
    assert_eq!(m.state_ai.providers.len(), 1, "working list is the stale one");
    assert_eq!(
        m.state_ai_known.as_ref().unwrap().providers.len(),
        1,
        "known did NOT adopt B's list wholesale"
    );
    assert_eq!(
        m.state_ai_known.as_ref().unwrap().provider.as_deref(),
        Some("X"),
        "the pick itself was acknowledged"
    );
    // Any later strict-including flush (exit flush
    // here) recomputes the diff: with per-op
    // adoption nothing is outstanding, and Y stays.
    m.flush_state_on_exit();
    let after_exit = std::fs::read_to_string(&path).unwrap();
    assert!(
        after_exit.contains("\"Y\""),
        "Y was clobbered by an outstanding stale SetAiProviders diff:\n{after_exit}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A7f.1 fold-artefact regression (the A7F probe 2,
/// landed permanently), with the granularity pin:
/// B changes the pick on disk and adds a model
/// override for another provider; A lands a model
/// override for X. The model commit must
/// acknowledge only X's entry in the known model
/// map — not the pick, not the whole map — so
/// neither B's pick nor B's other model entry can
/// be reverted by a derived op.
#[test]
fn a7f1_foreign_pick_survives_an_unrelated_model_override() {
    let (dir, path) = state_home("a7f1-pick");
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    m.state_ai.provider = Some("X".to_string());
    m.persist_state();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("ai_provider = \"X\"")
    );
    // B changes the pick on disk and adds a model
    // override for a different provider.
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        format!(
            "{}\n[ai_models]\n\"B\" = \"b/model\"\n",
            text.replace("ai_provider = \"X\"", "ai_provider = \"Y\"")
        ),
    )
    .unwrap();
    // A lands a model override (an unrelated field).
    m.state_ai.set_model("X", "x/model-1");
    m.persist_state();
    // The fold acknowledged only X's model entry:
    // the known pick is A's own landed X (never
    // B's Y), and B's model entry was not adopted
    // into the known map.
    let known = m.state_ai_known.as_ref().unwrap();
    assert_eq!(known.provider.as_deref(), Some("X"));
    assert_eq!(known.model_for("X"), Some("x/model-1"));
    assert_eq!(
        known.model_for("B"),
        None,
        "a model commit adopts only its own provider's entry"
    );
    assert_eq!(m.state_ai.provider.as_deref(), Some("X"));
    // The next flush therefore derives nothing, and
    // B's on-disk state stands.
    m.flush_state_on_exit();
    let after = std::fs::read_to_string(&path).unwrap();
    assert!(
        after.contains("ai_provider = \"Y\""),
        "B's pick was clobbered by a fold-derived SetAiProvider:\n{after}"
    );
    assert!(
        after.contains("\"B\" = \"b/model\""),
        "B's model entry survives:\n{after}"
    );
    assert!(
        after.contains("x/model-1"),
        "A's own override landed through the fresh transaction:\n{after}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A7f.1 viewer-fold regression (the viewer probe,
/// landed permanently): the same wholesale-fold
/// artefact existed on the viewer triple — B flips
/// `compact` on disk, A lands an unrelated theme
/// cycle, and the pre-fix fold adopted B's compact
/// into `known` while A's working compact stayed
/// false, so a later flush reverted B's toggle
/// with a `SetCompact` A never authored. Per-op
/// adoption acknowledges only the preset.
#[test]
fn a7f1_foreign_compact_survives_an_unrelated_theme_cycle() {
    let (dir, path) = state_home("a7f1-viewer");
    std::fs::write(
        &path,
        "preset = \"Default\"\ncompact = false\ncomments = false\n",
    )
    .unwrap();
    let stored = crate::state::load_from_path(&path);
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), stored, false);
    assert_eq!(m.state_known, Some((PresetId::Default, false, false)));
    // Process B flips compact on disk.
    std::fs::write(
        &path,
        "preset = \"Default\"\ncompact = true\ncomments = false\n",
    )
    .unwrap();
    // A lands an unrelated viewer change: one `t`
    // theme cycle through the ordinary persist path.
    press(&mut m, KeyCode::Char('t'));
    let after = std::fs::read_to_string(&path).unwrap();
    assert!(
        after.contains("compact = true"),
        "B's compact survives A's theme cycle:\n{after}"
    );
    assert!(
        after.contains("preset = \"Midnight\""),
        "A's own change landed:\n{after}"
    );
    // The fold acknowledged only the preset: known
    // compact is still A's reconciliation-basis
    // value (false), NOT B's adopted true.
    assert_eq!(
        m.state_known,
        Some((m.theme_set.active(), false, false)),
        "known adopted only the preset field"
    );
    assert!(!m.compact, "working compact is A's older value");
    // Any later flush derives ops from known vs
    // working: nothing is outstanding, so B's
    // compact stands.
    m.flush_state_on_exit();
    let after_exit = std::fs::read_to_string(&path).unwrap();
    assert!(
        after_exit.contains("compact = true"),
        "B's compact was clobbered by a fold-derived SetCompact:\n{after_exit}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A7f.1: genuine unlanded intent is not eaten by
/// the narrower fold. A authors a model override
/// in memory (never flushed); B commits a new
/// fallback provider in between; A then lands its
/// intent (plus a pick) through the ordinary
/// persist — the transaction applies to the fresh
/// file, the intent lands, B's provider survives,
/// and a further unrelated commit plus the exit
/// flush still cannot clobber it.
#[test]
fn a7f1_genuine_unlanded_intent_survives_an_intervening_foreign_commit() {
    let (dir, path) = state_home("a7f1-intent");
    let entry = |name: &str| {
        format!(
            "\n[[ai_providers]]\nname = \"{name}\"\nbase_url = \"http://localhost:9/v1\"\napi_key_env = \"\"\nmodel = \"\"\n"
        )
    };
    std::fs::write(&path, entry("X")).unwrap();
    let stored = crate::state::load_from_path(&path);
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), stored, false);
    // A's intent, authored in memory only.
    m.state_ai.set_model("X", "x/model-1");
    // B commits in between: fallback provider Y.
    std::fs::write(&path, format!("{}{}", entry("X"), entry("Y"))).unwrap();
    // A lands its intent, plus a pick.
    m.state_ai.provider = Some("X".to_string());
    m.persist_state();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("\"Y\""),
        "B's provider survives A's landing:\n{text}"
    );
    assert!(text.contains("ai_provider = \"X\""), "A's pick landed:\n{text}");
    assert!(
        text.contains("x/model-1"),
        "A's unlanded intent landed:\n{text}"
    );
    // The known basis adopted exactly the landed
    // fields — pick and X's model entry — and not
    // B's providers list.
    let known = m.state_ai_known.as_ref().unwrap();
    assert_eq!(known.provider.as_deref(), Some("X"));
    assert_eq!(known.model_for("X"), Some("x/model-1"));
    assert_eq!(known.providers.len(), 1, "B's list was not adopted");
    // A further unrelated commit, then the exit
    // flush: Y still stands.
    m.state_ai.set_model("X", "x/model-2");
    m.persist_state();
    m.flush_state_on_exit();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("\"Y\""),
        "B's provider survives A's later commits:\n{text}"
    );
    assert!(text.contains("x/model-2"), "A's second intent landed:\n{text}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A7f.1 first-write behaviour: no state file at
/// attach (known unpinned / empty). The first
/// viewer write completes the whole triple (the
/// historical first-write rule), the fold pins
/// exactly the written triple, and the first AI
/// write (a pick) pins only its own field in the
/// known slice. Nothing stays outstanding.
#[test]
fn a7f1_first_write_from_no_state_file() {
    let (dir, path) = state_home("a7f1-first-write");
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    assert!(!path.exists(), "attaching alone writes nothing");
    press(&mut m, KeyCode::Char('c'));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "preset = \"Default\"\ncompact = true\ncomments = false\n"
    );
    assert_eq!(
        m.state_known,
        Some((PresetId::Default, true, false)),
        "the first write pins the whole triple it wrote"
    );
    // The first AI write on the empty basis: a
    // pick lands alone.
    m.state_ai.provider = Some("X".to_string());
    m.persist_state();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("ai_provider = \"X\""), "{text}");
    let known = m.state_ai_known.as_ref().unwrap();
    assert_eq!(known.provider.as_deref(), Some("X"));
    assert!(
        known.providers.is_empty() && known.models.is_empty() && known.blocked.is_empty(),
        "only the pick field was acknowledged: {known:?}"
    );
    // Nothing outstanding: the exit flush leaves
    // the file byte-identical.
    m.flush_state_on_exit();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    std::fs::remove_dir_all(&dir).ok();
}

/// A7f.1 partially populated state: the file
/// states one viewer key and only the AI pick.
/// The viewer triple stays unpinned (so the next
/// viewer change completes it, per the first-write
/// rule), the stated compact applies, and on the
/// AI side a later pick change acknowledges only
/// the pick — a model override B added on disk in
/// the meantime is neither adopted into `known`
/// nor clobbered by the exit flush.
#[test]
fn a7f1_partially_populated_state_file() {
    let (dir, path) = state_home("a7f1-partial");
    std::fs::write(&path, "compact = true\nai_provider = \"X\"\n").unwrap();
    let stored = crate::state::load_from_path(&path);
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), stored, false);
    assert!(m.compact, "the stated compact applies");
    assert_eq!(
        m.state_known, None,
        "a partial file leaves the triple unpinned"
    );
    // The next viewer change completes the triple.
    press(&mut m, KeyCode::Char('t'));
    assert_eq!(
        m.state_known,
        Some((PresetId::Midnight, true, false)),
        "the completing write pins the triple it wrote"
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("preset = \"Midnight\"")
            && text.contains("compact = true")
            && text.contains("comments = false")
            && text.contains("ai_provider = \"X\""),
        "the triple completed around the stated keys:\n{text}"
    );
    // B adds a model override on disk; A changes
    // only the pick.
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}\n[ai_models]\n\"X\" = \"x/from-b\"\n")).unwrap();
    m.state_ai.provider = Some("Z".to_string());
    m.persist_state();
    let known = m.state_ai_known.as_ref().unwrap();
    assert_eq!(known.provider.as_deref(), Some("Z"));
    assert_eq!(
        known.model_for("X"),
        None,
        "B's model entry was not adopted by the pick commit"
    );
    m.flush_state_on_exit();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("x/from-b"),
        "B's model override survives:\n{text}"
    );
    assert!(
        text.contains("ai_provider = \"Z\""),
        "A's pick landed:\n{text}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn cycling_to_a_preset_persists_and_the_next_run_restores_it() {
    use crate::theme::PresetId;
    let (dir, path) = state_home("preset");
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    // Default -> Midnight -> Contrast -> Bare -> Matrix.
    for _ in 0..4 {
        press(&mut m, KeyCode::Char('t'));
    }
    assert_eq!(m.theme_set.active(), PresetId::Matrix);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "preset = \"Matrix\"\ncompact = false\ncomments = false\n"
    );
    let stored = crate::state::load_from_path(&path);
    let mut m2 = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m2.attach_state(Some(path.clone()), stored, false);
    assert_eq!(m2.theme_set.active(), PresetId::Matrix);
    assert_eq!(m2.theme, PresetId::Matrix.builtin_theme().unwrap());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn stored_custom_without_a_theme_file_falls_back_to_default() {
    let (dir, path) = state_home("custom-gone");
    // Model::new has no theme file, so Custom is not
    // available this run: the stored Custom cannot
    // apply and the startup selection stands. The
    // stored compact still applies — the fields are
    // independent.
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(
        Some(path.clone()),
        PersistedState {
            preset: Some("Custom".to_string()),
            compact: Some(true),
            comments: None,
            repo_bar: None,
            chrome_bar: None,
            keybindings: None,
            ai: gev_ai::aistate::AiSlice::default(),
        },
        false,
    );
    assert_eq!(m.theme_set.active(), PresetId::Default);
    assert!(m.compact);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn compact_flag_overrides_a_stored_false_and_persists_the_true() {
    let (dir, path) = state_home("flag");
    std::fs::write(&path, "preset = \"Bare\"\ncompact = false\n").unwrap();
    // Startup as main builds it for `--compact`: the
    // flag value is the model's initial compact.
    let mut m = Model::with_options(
        loaded_for("sample.rs", "fn main() {\n}\n"),
        LoadedTheme::built_in(),
        true,
    );
    let stored = crate::state::load_from_path(&path);
    m.attach_state(Some(path.clone()), stored, true);
    assert!(m.compact, "the flag wins over the stored false");
    assert_eq!(m.theme_set.active(), PresetId::Bare);
    // The effective pair was persisted at once.
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "preset = \"Bare\"\ncompact = true\ncomments = false\n"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Hold the state file's sidecar lock from the
/// test, so panel writes contend exactly as they
/// would against another gev process holding it.
fn hold_state_lock(path: &std::path::Path) -> std::fs::File {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .open(std::path::PathBuf::from(name))
        .unwrap();
    file.lock().unwrap();
    file
}

#[test]
fn a6c2_pending_write_retries_and_lands_the_latest_intent() {
    // A6c-2: a preference write that loses the
    // lock race leaves the change pending — the
    // in-memory choice stands, nothing lands —
    // and the event-loop retry applies the
    // *latest* intention (two toggles coalesce)
    // in a single transaction once the lock frees.
    let (dir, path) = state_home("a6c2-pending");
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    let lock = hold_state_lock(&path);
    press(&mut m, KeyCode::Char('c'));
    assert!(m.compact, "the toggle applies in memory at once");
    assert!(!path.exists(), "the contended write landed nothing");
    press(&mut m, KeyCode::Char('c'));
    assert!(!m.compact, "the second toggle is the latest intent");
    drop(lock);
    let before = crate::state::transact_count();
    m.poll_state_pending();
    assert_eq!(
        crate::state::transact_count() - before,
        1,
        "the retry is one transaction for the coalesced intent"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "preset = \"Default\"\ncompact = false\ncomments = false\n"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6c2_permanent_state_failure_is_disclosed_and_stops_retrying() {
    // A6c-2: a permanent failure (here the state
    // path's parent is a regular file, so no lock
    // or directory can ever be created) discloses
    // on the status line at once and is NOT
    // retried by the poll path — the transaction
    // count stays frozen across polls.
    let dir = std::env::temp_dir().join(format!("gev-a6c2-perm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, "a file, not a directory").unwrap();
    let path = blocker.join("state.toml");
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path), PersistedState::default(), false);
    press(&mut m, KeyCode::Char('c'));
    assert!(m.compact);
    let status = m.status.clone().unwrap_or_default();
    assert!(
        status.contains("preferences could not be saved"),
        "the failure is disclosed: {status}"
    );
    let before = crate::state::transact_count();
    m.poll_state_pending();
    m.poll_state_pending();
    assert_eq!(
        crate::state::transact_count(),
        before,
        "a permanent failure is not retried on the poll path"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6c2_exit_flush_makes_a_bounded_final_attempt() {
    // A6c-2: on exit, pending state gets one
    // bounded final attempt; while the lock is
    // still held it fails and the failure is
    // disclosed (the return value drives the
    // exit redraw), and once the lock frees the
    // same attempt lands the change silently.
    let (dir, path) = state_home("a6c2-exit");
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    let lock = hold_state_lock(&path);
    press(&mut m, KeyCode::Char('c'));
    assert!(m.compact);
    assert!(
        m.flush_state_on_exit(),
        "the failed final attempt asks for the disclosure redraw"
    );
    let status = m.status.clone().unwrap_or_default();
    assert!(
        status.contains("could not be saved"),
        "the exit failure is disclosed: {status}"
    );
    assert!(!path.exists(), "still nothing landed");
    drop(lock);
    assert!(
        !m.flush_state_on_exit(),
        "a landed flush has nothing to disclose"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "preset = \"Default\"\ncompact = true\ncomments = false\n"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6c2_transactions_per_user_action() {
    // A6c-2 measurement: one user action is one
    // state transaction (per persistence class
    // with changes outstanding). Counted through
    // the state layer's test counter on this
    // thread.
    let (dir, path) = state_home("a6c2-count");
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    let count = crate::state::transact_count;
    let n = count();
    press(&mut m, KeyCode::Char('c'));
    assert_eq!(count() - n, 1, "compact toggle: one transaction");
    let n = count();
    press(&mut m, KeyCode::Char('t'));
    assert_eq!(count() - n, 1, "theme cycle: one transaction");
    // Provider pick and model pick through the
    // switcher, as in the A6a panel pins.
    open_ai(&mut m, "http://127.0.0.1:9");
    m.ai.providers.push(ai::Provider {
        name: "second".to_string(),
        base_url: "http://127.0.0.1:9".to_string(),
        model: "second/model".to_string(),
        api_key_env: String::new(),
        auth: ai::AuthMethod::None,
        credential: String::new(),
    });
    m.ai.models_cache
        .push(("second".to_string(), Ok(stub_models())));
    let n = count();
    press_ctrl(&mut m, KeyCode::Char('p'));
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    assert_eq!(m.ai.active_provider, 1);
    assert_eq!(count() - n, 1, "provider pick: one transaction");
    let n = count();
    press(&mut m, KeyCode::Char('f'));
    press(&mut m, KeyCode::Char('r'));
    press(&mut m, KeyCode::Enter);
    assert_eq!(m.state_ai.model_for("second"), Some("vendor/free-one:free"));
    assert_eq!(count() - n, 1, "model pick: one transaction");
    std::fs::remove_dir_all(&dir).ok();

    // A fallback-provider add is the one action
    // that spans both classes: the strict
    // definition write, then the preference write
    // carrying the pick of the new provider.
    let dir = std::env::temp_dir().join(format!("gev-a6c2-countfb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cfg_dir = dir.join(".config").join("gev");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(cfg_dir.join("ai.toml"), "[other]\nx = 1\n").unwrap();
    let state_path = dir.join("state.toml");
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home_env = EnvRestore::set("HOME", dir.as_os_str());
    let mut m = two_root_model();
    m.attach_state(Some(state_path.clone()), PersistedState::default(), false);
    open_ai(&mut m, "http://127.0.0.1:9");
    let n = count();
    form_add_provider(&mut m, "Local", "http://localhost:11434/v1", "");
    // A6g flip (was 2): the add now runs through
    // the management layer, whose state-home add
    // lands the strict definition and the pick in
    // ONE transaction (the A6f-2 design), where
    // the panel's own two-step write used two.
    // The measured bound this pin exists for —
    // one user action, a small known number of
    // transactions, no write storm — still holds.
    assert_eq!(
        count() - n,
        1,
        "fallback add: the management layer's single state transaction"
    );
    let back = crate::state::load_from_path(&state_path);
    assert_eq!(back.ai.providers.len(), 1, "the definition landed");
    assert_eq!(
        back.ai.provider.as_deref(),
        Some("Local"),
        "the pick landed"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn m_switches_to_comments_view_and_reports_the_counts() {
    let mut m = Model::new(loaded_for("sample.py", COMMENT_RICH_PY));
    press(&mut m, KeyCode::Char('m'));
    assert_eq!(m.view, ViewKind::Comments);
    assert_eq!(
        m.status.as_deref(),
        Some("comments: 3 sections · 43% of lines")
    );
    // The persistent cue: the header carries the badge.
    assert!(m.header.contains("[comments]"), "{}", m.header);
    // The rows are the comment sections; the leading
    // code line is a root gap row, and compact hides
    // it here exactly as in structure view.
    let titles: Vec<&str> = m
        .rows
        .iter()
        .filter(|r| matches!(r.kind, RowKind::Section { .. }))
        .map(|r| r.text.as_str())
        .collect();
    assert_eq!(titles.len(), 3);
    assert!(titles[0].contains("Alpha section"));
    assert!(m.rows.iter().any(|r| matches!(r.kind, RowKind::RootLine { line_no: 1 })));
    press(&mut m, KeyCode::Char('c'));
    assert!(!m.rows.iter().any(|r| matches!(r.kind, RowKind::RootLine { .. })));
    press(&mut m, KeyCode::Char('c'));
    // And back out: structure view, badge gone.
    press(&mut m, KeyCode::Char('m'));
    assert_eq!(m.view, ViewKind::Structure);
    assert_eq!(m.status.as_deref(), Some("comments: off"));
    assert!(!m.header.contains("[comments]"));
}

#[test]
fn m_on_an_unsupported_language_refuses_with_a_notice() {
    let mut m = Model::new(loaded_for("data.json", "{\"a\": 1}\n"));
    press(&mut m, KeyCode::Char('m'));
    assert_eq!(m.view, ViewKind::Structure);
    assert_eq!(
        m.status.as_deref(),
        Some("comments: no comment profile for json")
    );
}

#[test]
fn m_with_too_few_sections_refuses_until_pressed_twice() {
    let mut m = Model::new(loaded_for("sample.py", "# Only section\nx = 1\n"));
    press(&mut m, KeyCode::Char('m'));
    assert_eq!(m.view, ViewKind::Structure);
    assert_eq!(
        m.status.as_deref(),
        Some(
            "comments: only 1 section (50% of lines) — not much to show · press m again to show anyway"
        )
    );
    // Another key in between disarms the force press:
    // the next `m` refuses again instead of switching.
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Char('m'));
    assert_eq!(m.view, ViewKind::Structure);
    // Two in a row: the second press outranks the gate.
    press(&mut m, KeyCode::Char('m'));
    assert_eq!(m.view, ViewKind::Comments);
    assert_eq!(
        m.status.as_deref(),
        Some("comments: 1 section · 50% of lines")
    );
}

#[test]
fn enter_in_comments_view_refuses_to_edit() {
    let mut m = Model::new(loaded_for("sample.py", COMMENT_RICH_PY));
    press(&mut m, KeyCode::Char('m'));
    assert_eq!(m.view, ViewKind::Comments);
    // Select a comment section row, then Enter.
    m.selected = m
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::Section { .. }))
        .unwrap();
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_none());
    assert_eq!(
        m.status.as_deref(),
        Some("editing isn't available in comments view yet")
    );
}

#[test]
fn comments_choice_persists_and_restores_only_where_it_applies() {
    let (dir, path) = state_home("comments");
    let mut m = Model::new(loaded_for("sample.py", COMMENT_RICH_PY));
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    press(&mut m, KeyCode::Char('m'));
    assert_eq!(m.view, ViewKind::Comments);
    // Write-through: the file already holds the choice.
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("comments = true"), "{text}");
    // The next run over the same file restores the view.
    let stored = crate::state::load_from_path(&path);
    let mut m2 = Model::new(loaded_for("sample.py", COMMENT_RICH_PY));
    m2.attach_state(Some(path.clone()), stored.clone(), false);
    assert_eq!(m2.view, ViewKind::Comments);
    // Over a file where the gate cannot pass, the same
    // stored choice starts in structure view and the
    // attach rewrites nothing.
    let before = std::fs::read_to_string(&path).unwrap();
    let mut m3 = Model::new(loaded_for("sample.py", "x = 1\n"));
    m3.attach_state(Some(path.clone()), stored, false);
    assert_eq!(m3.view, ViewKind::Structure);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_run_without_attach_never_writes_state() {
    // Models main never attaches (dumps, tests) hold
    // no state path: the same key presses write
    // nothing anywhere.
    let mut m = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    press(&mut m, KeyCode::Char('c'));
    press(&mut m, KeyCode::Char('t'));
    assert!(m.compact);
    assert_eq!(m.theme_set.active(), PresetId::Midnight);
    assert!(m.state_path.is_none());
}

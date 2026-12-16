use super::super::ai_panel::{SettingId, SETTING_ROWS};
use super::*;
use crate::ai;

// ---- C3.2: inline settings interface -----
//
// The registry-side tests live in `crate::commands`;
// these cover the panel side: opening and dismissal,
// navigation, the deferred highlight-vs-exact rule,
// named-profile edits through the shared operations,
// assignment vs conversation binding, default-profile
// limitations, appearance ownership, the prompt edit,
// the keyboard reference, selector reuse, and real
// inline-viewport rendering.

/// A panel bound to the named profile `work`
/// (Alpha / profile/m, extra "be terse") under a
/// ConfigHome with an attached state file.
fn c32_named_panel(
    tag: &str,
) -> (ConfigHome, Model, std::path::PathBuf, std::path::PathBuf) {
    let (home, mut m, state_path) = a7f2_panel(
        tag,
        A6A_TWO_PROVIDERS,
        "profile_editor = \"work\"\n",
    );
    let profiles = home.config_dir().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    let profile_path = profiles.join("work.toml");
    std::fs::write(
        &profile_path,
        "provider = \"Alpha\"\nmodel = \"profile/m\"\nsystem_prompt_extra = \"be terse\"\n",
    )
    .unwrap();
    std::fs::write(
        profiles.join("other.toml"),
        "provider = \"Beta\"\nmodel = \"beta/m2\"\n",
    )
    .unwrap();
    m.open_ai_panel();
    assert!(m.ai.open, "the panel opened");
    assert_eq!(
        m.ai.bound_profile.as_deref(),
        Some("work"),
        "the conversation bound the assigned profile"
    );
    (home, m, state_path, profile_path)
}

#[test]
fn c32_settings_opens_navigates_and_dismisses() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings");
    assert!(m.ai.settings.is_some(), "/settings opened the view");
    assert_eq!(c32_settings(&m).selected, 0);
    // Navigation clamps at both ends.
    press(&mut m, KeyCode::Up);
    assert_eq!(c32_settings(&m).selected, 0);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    assert_eq!(c32_settings(&m).selected, 2);
    // Typing does not reach the chat input while
    // the view owns the keys.
    type_text(&mut m, "hello");
    assert!(m.ai.input.is_empty(), "settings owns the keys: {:?}", m.ai.input);
    // Esc returns to ordinary chat; the panel and
    // the conversation are untouched.
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.settings.is_none(), "Esc closed the settings view");
    assert!(m.ai.open, "the panel stays open");
    type_text(&mut m, "hello");
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(
        lock_unpoisoned(&bodies).len(),
        1,
        "ordinary chat sends again after settings closes"
    );
}

#[test]
fn c32_nested_commands_focus_their_setting() {
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    for (command, row) in [
        ("/settings/ai/profile", SettingId::Profile),
        ("/settings/ai/context", SettingId::Context),
        ("/settings/ai/need", SettingId::Need),
        ("/settings/ai/prompt", SettingId::Prompt),
        ("/settings/ui/theme", SettingId::Theme),
        ("/settings/ui/compact", SettingId::Compact),
    ] {
        c31_run(&mut m, command);
        let s = c32_settings(&m);
        assert_eq!(
            SETTING_ROWS[s.selected], row,
            "{command} focused its setting"
        );
        press(&mut m, KeyCode::Esc);
        assert!(m.ai.settings.is_none(), "{command}: Esc closed the view");
    }
    // The keyboard command opens the full-viewport shortcut grid
    // over the settings view (C3.3B); Esc returns to the rows, a
    // second Esc exits.
    c31_run(&mut m, "/settings/keyboard");
    assert!(m.shortcut_grid.is_some(), "/settings/keyboard opened the shortcut grid");
    assert_eq!(SETTING_ROWS[c32_settings(&m).selected], SettingId::Keyboard);
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none(), "Esc left the shortcut grid");
    assert!(m.ai.settings.is_some(), "the settings rows are back");
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.settings.is_none());
}

#[test]
fn c32_highlighted_suggestion_beats_a_different_exact_match() {
    // C3.1's deferred concern, C3.2: "/model" is an
    // exact match for /model, but the user navigates
    // the highlight to /settings/ai/model — the
    // explicit highlight must execute, not the exact
    // textual match.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/model");
    let hits = m.cmd_suggestions().expect("command mode");
    assert_eq!(
        hits.iter().map(|s| s.path).collect::<Vec<_>>(),
        vec!["/model", "/settings/ai/model"]
    );
    press(&mut m, KeyCode::Down);
    assert_eq!(m.ai.cmd_selected, 1);
    press(&mut m, KeyCode::Enter);
    let s = c32_settings(&m);
    assert_eq!(
        SETTING_ROWS[s.selected],
        SettingId::Model,
        "the highlighted /settings/ai/model executed, not exact /model"
    );
    assert!(m.ai.dropdown.is_some(), "its model selector opened");
}

#[test]
fn c32_malformed_nested_paths_never_execute() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    for bad in ["/settings//ai/need", "/settings/ai/need/", "/settings/./ai/need"] {
        c31_run(&mut m, bad);
        assert!(m.ai.settings.is_none(), "{bad} opened nothing");
        assert!(
            ai_notices(&m).iter().any(|n| n.contains("unknown command")),
            "{bad} was refused locally as an unknown command"
        );
        assert_eq!(m.ai.input, bad, "the refused input is preserved");
        m.ai.input.clear();
        m.ai.input_cursor = 0;
    }
    assert!(
        lock_unpoisoned(&bodies).is_empty(),
        "no malformed path dispatched a chat request"
    );
}

#[test]
fn c32ux_help_is_an_unknown_command() {
    // C3.2 UX revision: /help was removed from the
    // registry and dispatch — the searchable
    // suggestion list itself is command discovery.
    // The token now takes the normal
    // unknown-command route: refused locally, input
    // preserved, nothing dispatched.
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/help");
    let hits = m.cmd_suggestions().expect("command mode is active");
    assert!(hits.is_empty(), "/help matches nothing now: {hits:?}");
    press(&mut m, KeyCode::Enter);
    assert_eq!(m.ai.input, "/help", "the refused input is preserved");
    assert!(
        ai_notices(&m).iter().any(|n| n.contains("unknown command")),
        "/help was refused as an unknown command: {:?}",
        ai_notices(&m)
    );
    assert!(
        !ai_notices(&m).iter().any(|n| n.contains("local commands:")),
        "no help listing is produced"
    );
    assert!(lock_unpoisoned(&bodies).is_empty(), "no chat dispatch");
}

#[test]
fn c32ux_bare_slash_top_level_and_queries_surface_nested() {
    // C3.2 UX revision: `/` alone lists only the
    // top-level commands; nested commands surface
    // only under a relevant non-empty query — a
    // final segment, or a partial canonical path.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    let query = |m: &mut Model, text: &str| {
        m.ai.input = text.to_string();
        m.ai.input_cursor = text.chars().count();
        m.ai.cmd_dismissed = false;
        m.ai.cmd_selected = 0;
        m.cmd_suggestions()
            .expect("command mode")
            .iter()
            .map(|s| s.path)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        query(&mut m, "/"),
        vec!["/model", "/provider", "/clear", "/settings"]
    );
    assert_eq!(query(&mut m, "/need"), vec!["/settings/ai/need"]);
    assert_eq!(query(&mut m, "/theme"), vec!["/settings/ui/theme"]);
    assert_eq!(
        query(&mut m, "/settings/ui"),
        vec!["/settings/ui/theme", "/settings/ui/compact", "/settings/ui/chrome", "/settings/ui/git"]
    );
    // Descriptions remain searchable internally:
    // "retrieval" appears only in the NEED
    // command's (undisplayed) description.
    assert_eq!(query(&mut m, "/retrieval"), vec!["/settings/ai/need"]);
}

#[test]
fn c32ux_suggestion_rows_show_paths_only_without_a_header() {
    // Rendered at a real inline viewport (80x24):
    // suggestion rows are canonical paths only —
    // no navigation-instruction header, no
    // description text.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "/");
    let _ = draw_text(&mut m, 80, 24);
    let joined = draw_text(&mut m, 80, 24).join("\n");
    assert!(joined.contains("/model"), "a top-level row is drawn:\n{joined}");
    assert!(
        !joined.contains("commands ·"),
        "no navigation header row:\n{joined}"
    );
    assert!(
        !joined.contains("choose the model") && !joined.contains("open the inline settings view"),
        "no description text in the rows:\n{joined}"
    );
    // The window follows the selection to the last
    // top-level row.
    for _ in 0..3 {
        press(&mut m, KeyCode::Down);
    }
    let _ = draw_text(&mut m, 80, 24);
    let joined = draw_text(&mut m, 80, 24).join("\n");
    assert!(
        joined.contains("/settings"),
        "the selected /settings row is drawn:\n{joined}"
    );
    // A nested query renders the nested path only.
    m.ai.input = "/need".to_string();
    m.ai.input_cursor = 5;
    m.ai.cmd_dismissed = false;
    m.ai.cmd_selected = 0;
    let _ = draw_text(&mut m, 80, 24);
    let joined = draw_text(&mut m, 80, 24).join("\n");
    assert!(
        joined.contains("/settings/ai/need"),
        "the nested row is drawn:\n{joined}"
    );
    assert!(
        !joined.contains("NEED retrieval capability"),
        "its description is not drawn:\n{joined}"
    );
}

#[test]
fn c32_named_profile_context_and_need_edits_persist() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m, _state_path, profile_path) = c32_named_panel("c32-named-edits");
    assert!(m.ai.profile.capabilities.need, "NEED starts enabled");
    assert_eq!(
        m.ai.session.config().map(|c| c.capabilities.need),
        Some(true),
        "the open conversation captured NEED enabled"
    );
    c31_run(&mut m, "/settings/ai/need");
    assert_eq!(SETTING_ROWS[c32_settings(&m).selected], SettingId::Need);
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Left);
    let text = std::fs::read_to_string(&profile_path).unwrap();
    assert!(
        text.contains("need = false"),
        "the shared update wrote the profile file:\n{text}"
    );
    assert!(
        !m.ai.profile.capabilities.need,
        "the bound profile was reloaded from the committed file"
    );
    assert!(
        c32_settings(&m)
            .notice
            .as_deref()
            .unwrap_or("")
            .contains("NEED retrieval: off"),
        "the change was confirmed in the view"
    );
    // The captured conversation config is untouched:
    // behavioral edits adopt on the NEXT turn.
    assert_eq!(
        m.ai.session.config().map(|c| c.capabilities.need),
        Some(true),
        "the captured config retains NEED enabled until the next turn"
    );
    // Context: one row up, Right cycles view -> folded.
    press(&mut m, KeyCode::Up);
    assert_eq!(SETTING_ROWS[c32_settings(&m).selected], SettingId::Context);
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Right);
    let text = std::fs::read_to_string(&profile_path).unwrap();
    assert!(
        text.contains("context_policy = \"folded\""),
        "the context policy persisted:\n{text}"
    );
    assert_eq!(m.ai.profile.context_policy, Some(ai::ContextPolicy::Folded));
    // Persistence across reopen: close everything,
    // reopen — the bound profile reloads from disk.
    press(&mut m, KeyCode::Esc);
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.open);
    m.open_ai_panel();
    assert!(!m.ai.profile.capabilities.need, "NEED stayed off across reopen");
    assert_eq!(m.ai.profile.context_policy, Some(ai::ContextPolicy::Folded));
}

#[test]
fn c32_assignment_change_applies_to_the_next_conversation_only() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m, state_path, _profile_path) = c32_named_panel("c32-assignment");
    assert_eq!(
        m.ai.session.config().map(|c| c.profile_name.clone()),
        Some("work".to_string())
    );
    c31_run(&mut m, "/settings");
    assert_eq!(SETTING_ROWS[c32_settings(&m).selected], SettingId::Profile);
    // [default, other, work]: Left from work -> other.
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Left);
    assert_eq!(m.state_ai.profile_editor.as_deref(), Some("other"));
    let text = std::fs::read_to_string(&state_path).unwrap();
    assert!(
        text.contains("profile_editor = \"other\""),
        "the assignment persisted through the shared state op:\n{text}"
    );
    // The live conversation keeps its binding and
    // its captured config.
    assert_eq!(m.ai.bound_profile.as_deref(), Some("work"));
    assert_eq!(
        m.ai.session.config().map(|c| c.profile_name.clone()),
        Some("work".to_string()),
        "no silent rebind of the current conversation"
    );
    // The next conversation binds the new assignment.
    press(&mut m, KeyCode::Esc);
    c31_run(&mut m, "/clear");
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.open);
    m.open_ai_panel();
    assert_eq!(m.ai.bound_profile.as_deref(), Some("other"));
    assert_eq!(
        m.ai.session.config().map(|c| c.profile_name.clone()),
        Some("other".to_string())
    );
}

#[test]
fn c32_assignment_without_a_state_file_is_disclosed_not_saved() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("c32-assignment-nostate");
    home.write_ai_toml(A6A_TWO_PROVIDERS);
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings");
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Right);
    let notice = c32_settings(&m).notice.clone().unwrap_or_default();
    assert!(
        notice.contains("could not be saved"),
        "the failure was disclosed in the view: {notice}"
    );
    assert!(
        m.state_ai.profile_editor.is_none(),
        "an unsaved assignment is not shown as saved"
    );
    drop(home);
}

#[test]
fn c32_default_profile_rows_are_display_only() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m, _state_path) = a7f2_panel("c32-default-rows", A6A_TWO_PROVIDERS, "");
    m.open_ai_panel();
    assert!(m.ai.profile.is_default(), "the built-in default profile is bound");
    c31_run(&mut m, "/settings/ai/need");
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Right);
    let notice = c32_settings(&m).notice.clone().unwrap_or_default();
    assert!(
        notice.contains("always on for the built-in default profile"),
        "default NEED is explained, not edited: {notice}"
    );
    press(&mut m, KeyCode::Up);
    assert_eq!(SETTING_ROWS[c32_settings(&m).selected], SettingId::Context);
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Right);
    let notice = c32_settings(&m).notice.clone().unwrap_or_default();
    assert!(
        notice.contains("ai.toml"),
        "default context policy names its ai.toml home: {notice}"
    );
    // No profile file was created for the built-in:
    // the default never acquires a writable file.
    assert!(
        !home.config_dir().join("profiles").join("default.toml").exists(),
        "no implicit default profile file"
    );
    assert_eq!(
        m.ai.session.config().map(|c| c.capabilities.need),
        Some(true),
        "NEED remains enabled under the default profile"
    );
}

#[test]
fn c32_theme_and_compact_are_editor_preferences() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (home, mut m, state_path) = a7f2_panel("c32-appearance", A6A_TWO_PROVIDERS, "");
    m.open_ai_panel();
    c31_run(&mut m, "/settings/ui/theme");
    assert_eq!(m.theme_set.active(), crate::theme::PresetId::Default);
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Right);
    assert_eq!(m.theme_set.active(), crate::theme::PresetId::Midnight);
    press(&mut m, KeyCode::Down);
    assert_eq!(SETTING_ROWS[c32_settings(&m).selected], SettingId::Compact);
    assert!(!m.compact);
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Right);
    assert!(m.compact, "compact toggled through the existing operation");
    let text = std::fs::read_to_string(&state_path).unwrap();
    assert!(text.contains("Midnight"), "the theme persisted:\n{text}");
    assert!(text.contains("compact = true"), "compact persisted:\n{text}");
    // Appearance changes never touch AI profiles:
    // no profiles directory was created at all.
    assert!(
        !home.config_dir().join("profiles").exists(),
        "appearance edits created no profile state"
    );
}

#[test]
fn c32_prompt_edit_saves_and_failure_is_disclosed() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m, _state_path, profile_path) = c32_named_panel("c32-prompt");
    c31_run(&mut m, "/settings/ai/prompt");
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Enter);
    assert!(c32_settings(&m).prompt_edit, "Enter opened the prompt edit");
    assert_eq!(m.ai.input, "be terse", "the input holds the current extra");
    type_text(&mut m, "!");
    press(&mut m, KeyCode::Enter);
    assert!(!c32_settings(&m).prompt_edit, "Enter committed the edit");
    assert!(m.ai.input.is_empty(), "the chat input was restored");
    let text = std::fs::read_to_string(&profile_path).unwrap();
    assert!(
        text.contains("system_prompt_extra = \"be terse!\""),
        "the extra persisted through update_profile:\n{text}"
    );
    assert_eq!(
        m.ai.profile.system_prompt_extra.as_deref(),
        Some("be terse!"),
        "the bound profile reloaded the committed extra"
    );
    // Failure: corrupt the standing file — the
    // shared update refuses (the file must parse
    // before it is edited), the edit stays open
    // with its text, and the failure is disclosed.
    std::fs::write(&profile_path, "provider = [\n").unwrap();
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Enter);
    assert!(c32_settings(&m).prompt_edit, "the prompt edit reopened");
    type_text(&mut m, "x");
    press(&mut m, KeyCode::Enter);
    assert!(c32_settings(&m).prompt_edit, "a failed commit keeps the edit open");
    let notice = c32_settings(&m).notice.clone().unwrap_or_default();
    assert!(
        notice.contains("could not save"),
        "the failure was disclosed, not shown as saved: {notice}"
    );
    assert_eq!(
        std::fs::read_to_string(&profile_path).unwrap(),
        "provider = [\n",
        "nothing was written"
    );
    // Esc cancels the edit and restores the input.
    press(&mut m, KeyCode::Esc);
    assert!(!c32_settings(&m).prompt_edit);
    assert!(m.ai.input.is_empty(), "the chat input was restored on cancel");
}

#[test]
fn c32_keyboard_reference_is_searchable_and_accurate() {
    // C3.3B replaced the read-only reference with the shortcut
    // grid; the registry-derived content is covered by the
    // C3.3B tests below. This test keeps the C3.2 command path
    // verified: /settings/keyboard opens the grid over settings.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings/keyboard");
    assert!(m.shortcut_grid.is_some());
    assert!(c32_settings(&m).selected < SETTING_ROWS.len());
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none());
    assert!(m.ai.settings.is_some());
}

#[test]
fn c32_settings_provider_row_reuses_the_existing_selector() {
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings/ai/provider");
    assert!(m.ai.settings.is_some(), "settings opened under the selector");
    assert!(m.ai.dropdown.is_some(), "the existing provider selector opened");
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.dropdown.is_none(), "Esc closed the selector first");
    assert!(m.ai.settings.is_some(), "settings is still open beneath it");
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.settings.is_none(), "a second Esc returned to chat");
    assert!(m.ai.open);
}

#[test]
fn c32_settings_render_in_the_real_inline_viewport() {
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings");
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let flat = c31_e2_squash(&drawn);
    assert!(flat.contains("settings · ↑↓ select"), "the header renders:\n{}", drawn.join("\n"));
    assert!(flat.contains("AI profile"), "the group renders");
    assert!(flat.contains("profile (editor assignment)"), "the first row renders");
    assert!(
        flat.contains("state.toml · applies to the next conversation"),
        "the assignment scope renders"
    );
    // The window follows the selection: navigating
    // to the NEED row brings it into the real
    // viewport, and the last row is reachable too.
    for _ in 0..4 {
        press(&mut m, KeyCode::Down);
    }
    assert_eq!(SETTING_ROWS[c32_settings(&m).selected], SettingId::Need);
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let flat = c31_e2_squash(&drawn);
    assert!(flat.contains("NEED retrieval"), "the selected NEED row is visible:\n{}", drawn.join("\n"));
    for _ in 0..6 {
        press(&mut m, KeyCode::Down);
    }
    assert_eq!(SETTING_ROWS[c32_settings(&m).selected], SettingId::Keyboard);
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let flat = c31_e2_squash(&drawn);
    assert!(flat.contains("keyboard shortcuts"), "the last row is visible:\n{}", drawn.join("\n"));
    // A constrained viewport prioritizes the
    // SELECTED row over the decorative header
    // (C3.2 E1/B2): at 40x10 the transcript area
    // holds a single row, and it shows the selected
    // setting and its value — not the wrapped
    // header that used to consume it (the old
    // assertion here, that the header survives,
    // masked exactly that blocker).
    press(&mut m, KeyCode::Esc);
    c31_run(&mut m, "/settings");
    let drawn = c31_e3_draw(&mut m, 40, 10);
    let flat = c31_e2_squash(&drawn);
    assert!(
        flat.contains("profile (editor assignment):"),
        "the selected row survives at 40x10:\n{}",
        drawn.join("\n")
    );
}

// ---- C3.2 E1 corrective round: B1/B2/B3 regression tests -----

#[test]
fn c32_e1_trailing_slash_paths_never_discover_or_execute() {
    // E1 Blocker 1: a trailing slash after an
    // intermediate segment prefix-matched the
    // children in discovery, and Enter executed the
    // auto-highlighted first child — while strict
    // resolution refused the same tokens. Malformed
    // input must take the unknown-command route:
    // no suggestions, no execution, input preserved.
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["answer"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    for bad in [
        "/settings/",
        "/settings/ai/",
        "/settings/ui/",
        "/ai/",
        "/ui/",
        "/SETTINGS/",
    ] {
        type_text(&mut m, bad);
        let hits = m.cmd_suggestions().expect("command mode is active");
        assert!(
            hits.is_empty(),
            "{bad} discovered suggestions: {}",
            hits.iter().map(|s| s.path).collect::<Vec<_>>().join(", ")
        );
        press(&mut m, KeyCode::Enter);
        assert!(m.ai.settings.is_none(), "{bad} executed a command");
        assert_eq!(m.ai.input, bad, "{bad}: the refused input is preserved");
        assert!(
            ai_notices(&m).iter().any(|n| n.contains("unknown command")),
            "{bad} was refused as an unknown command"
        );
        m.ai.input.clear();
        m.ai.input_cursor = 0;
    }
    assert!(
        lock_unpoisoned(&bodies).is_empty(),
        "no malformed path dispatched a chat request"
    );
    // Valid nested discovery is retained.
    type_text(&mut m, "/settings/ui");
    let hits = m.cmd_suggestions().expect("command mode is active");
    assert_eq!(
        hits.iter().map(|s| s.path).collect::<Vec<_>>(),
        vec!["/settings/ui/theme", "/settings/ui/compact", "/settings/ui/chrome", "/settings/ui/git"],
        "valid nested discovery still surfaces the children"
    );
}

#[test]
fn c32_e1_settings_scope_visible_at_80x24() {
    // E1 Blocker 2 (80x24 leg): the selected row's
    // scope line was cut by the window, so the
    // default profile's context/NEED limitations —
    // essential scope information — were not shown
    // for the selected setting.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings/ai/context");
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let flat = c31_e2_squash(&drawn);
    assert!(
        flat.contains("context policy:"),
        "the selected row renders:\n{}",
        drawn.join("\n")
    );
    assert!(
        flat.contains("no editor operation"),
        "the default context limitation (its scope line) renders:\n{}",
        drawn.join("\n")
    );
    press(&mut m, KeyCode::Esc);
    c31_run(&mut m, "/settings/ai/need");
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let flat = c31_e2_squash(&drawn);
    assert!(
        flat.contains("NEED retrieval: on"),
        "the selected NEED row renders:\n{}",
        drawn.join("\n")
    );
    assert!(
        flat.contains("always on (C2)"),
        "the default NEED limitation (its scope line) renders:\n{}",
        drawn.join("\n")
    );
}

#[test]
fn c32_e1_settings_selection_and_feedback_visible_when_constrained() {
    // E1 Blocker 2 (constrained legs): at 40x10 only
    // the wrapped header rendered — no selected row
    // at all; at 60x16 header + notice consumed every
    // row and hid the selection. The selected row,
    // its value and the current feedback outrank the
    // decorative header and surrounding rows.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings");
    let drawn = c31_e3_draw(&mut m, 40, 10);
    let flat = c31_e2_squash(&drawn);
    assert!(
        flat.contains("profile (editor assignment):"),
        "at 40x10 the selected row and its value render, not just the header:\n{}",
        drawn.join("\n")
    );
    // Feedback present, at 60x16: the selected row
    // and the feedback must BOTH render.
    press(&mut m, KeyCode::Esc);
    c31_run(&mut m, "/settings/ai/need");
    let _ = c31_e3_draw(&mut m, 80, 24);
    press(&mut m, KeyCode::Right);
    let notice = c32_settings(&m).notice.clone().unwrap_or_default();
    assert!(
        notice.contains("always on for the built-in default profile"),
        "the explaining notice was produced: {notice}"
    );
    let drawn = c31_e3_draw(&mut m, 60, 16);
    let flat = c31_e2_squash(&drawn);
    assert!(
        flat.contains("NEED retrieval: on"),
        "at 60x16 the selected row renders beside the feedback:\n{}",
        drawn.join("\n")
    );
    assert!(
        flat.contains("NEED is always on for the built-in default profile"),
        "at 60x16 the feedback renders too:\n{}",
        drawn.join("\n")
    );
}

#[test]
fn c32_e1_blind_mutation_blocked_when_selection_not_presented() {
    // E1 Blocker 2 (blind-mutation leg): if the
    // selected setting and its value/scope cannot be
    // displayed through the actual draw, a mutation
    // key must not execute — fail closed, state
    // untouched — and enlarging + a presenting draw
    // re-enables the change (the arm-retry shape).
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let (_home, mut m, state_path) = a7f2_panel("c32-e1-blind", A6A_TWO_PROVIDERS, "");
    m.open_ai_panel();
    c31_run(&mut m, "/settings/ui/compact");
    assert_eq!(SETTING_ROWS[c32_settings(&m).selected], SettingId::Compact);
    assert!(!m.compact);
    // At 40x10 the transcript area holds one row:
    // the label fits, its scope line cannot — no
    // complete presentation of the selected setting.
    let drawn = c31_e3_draw(&mut m, 40, 10);
    let flat = c31_e2_squash(&drawn);
    assert!(
        flat.contains("compact mode: off"),
        "repro geometry: the label line renders at 40x10:\n{}",
        drawn.join("\n")
    );
    assert!(
        !flat.contains("editor preference"),
        "repro geometry: the scope line does not fit at 40x10:\n{}",
        drawn.join("\n")
    );
    press(&mut m, KeyCode::Right);
    assert!(!m.compact, "a blind Right must not toggle compact");
    let notice = c32_settings(&m).notice.clone().unwrap_or_default();
    assert!(
        notice.contains("not fully visible"),
        "the blocked press explains itself in the view: {notice}"
    );
    let text = std::fs::read_to_string(&state_path).unwrap();
    assert!(
        !text.contains("compact = true"),
        "the state file is untouched by the blocked press:\n{text}"
    );
    // Enlarge: a presenting draw records the
    // presentation and the same key now works.
    let _ = c31_e3_draw(&mut m, 80, 24);
    press(&mut m, KeyCode::Right);
    assert!(m.compact, "after a presenting draw the change executes");
}

#[test]
fn c32_e1_selector_failure_feedback_visible_in_settings() {
    // E1 Blocker 3: a provider pick made through the
    // selector opened from settings fails to persist
    // (the bound profile file is corrupt); the
    // failure must be visible IN the settings view
    // after returning from the selector, with the
    // old effective value still shown.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    // E2 regression cell (Hana's original E1
    // configuration): Alpha's env key is NOT set, so
    // the same pick that fails to persist also emits
    // the informational key-setup hint afterwards.
    // Errors take precedence: the hint must not
    // displace the save failure in the settings
    // view's feedback.
    std::env::remove_var("GEV_A6A_ALPHA_KEY");
    let (_home, mut m, _state_path, profile_path) = c32_named_panel("c32-e1-selfail");
    let before = std::fs::read_to_string(&profile_path).unwrap();
    std::fs::write(&profile_path, "provider = [\n").unwrap();
    c31_run(&mut m, "/settings/ai/provider");
    assert!(m.ai.dropdown.is_some(), "the provider selector opened over settings");
    assert!(m.ai.settings.is_some(), "settings is open beneath it");
    // Pick Beta (the second provider row). The
    // pick may move the switcher to Beta's model
    // list; Esc returns from the selector either way.
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Enter);
    if m.ai.dropdown.is_some() {
        press(&mut m, KeyCode::Esc);
    }
    assert!(m.ai.dropdown.is_none(), "the selector closed after the pick");
    assert!(m.ai.settings.is_some(), "settings is still open");
    let notice = c32_settings(&m).notice.clone().unwrap_or_default();
    assert!(
        notice.contains("could not be saved"),
        "the failure is the settings view's feedback: {notice}"
    );
    // The rendered settings view shows the failure
    // and the OLD effective value.
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let flat = c31_e2_squash(&drawn);
    assert!(
        flat.contains("could not be saved"),
        "the failure renders in the settings view:\n{}",
        drawn.join("\n")
    );
    assert!(
        flat.contains("provider: Alpha"),
        "the old effective value is still shown:\n{}",
        drawn.join("\n")
    );
    assert_eq!(
        std::fs::read_to_string(&profile_path).unwrap(),
        "provider = [\n",
        "nothing was written by the failed pick"
    );
    assert_ne!(before, "provider = [\n", "the fixture started valid");
}

#[test]
fn c32_e2_long_cjk_prompt_opens_the_editor_at_80x24() {
    // E2 corrective regression (Blocker 2 gate): a
    // named profile whose system-prompt extra is a
    // long wide-character value (60 CJK chars, shown
    // truncated to 48 + …) is fully displayed at
    // 80x24 — label, wrapped value and scope all in
    // frame — yet presentation never records,
    // because the readback row-join inserts a space
    // inside the wrapped unspaced value. Opening the
    // prompt editor is a NON-MUTATING NAVIGATION
    // action (Jojo's E2 ruling): Enter on the prompt
    // row must open it without presentation of the
    // entire existing value. The opening itself
    // writes nothing; committing stays the existing
    // gated-by-feedback update_profile path.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let extra = "設".repeat(60);
    let (home, mut m, _state_path) = a7f2_panel(
        "c32-e2-cjk-prompt",
        A6A_TWO_PROVIDERS,
        "profile_editor = \"work\"\n",
    );
    let profiles = home.config_dir().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    let profile_path = profiles.join("work.toml");
    std::fs::write(
        &profile_path,
        format!(
            "provider = \"Alpha\"\nmodel = \"profile/m\"\nsystem_prompt_extra = \"{extra}\"\n"
        ),
    )
    .unwrap();
    let before = std::fs::read_to_string(&profile_path).unwrap();
    m.open_ai_panel();
    assert_eq!(m.ai.bound_profile.as_deref(), Some("work"));
    c31_run(&mut m, "/settings/ai/prompt");
    assert_eq!(
        SETTING_ROWS[c32_settings(&m).selected],
        SettingId::Prompt,
        "the prompt row is selected"
    );
    // The real inline viewport at 80x24: the row IS
    // displayed (label and the truncated value are
    // in frame) — this is Hana's reported cell.
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let flat = c31_e2_squash(&drawn);
    assert!(
        flat.contains("system prompt extra"),
        "repro geometry: the prompt row renders at 80x24:\n{}",
        drawn.join("\n")
    );
    // Enter opens the editor with the full existing
    // value loaded — no presentation of the entire
    // value required, and the opening writes
    // nothing.
    press(&mut m, KeyCode::Enter);
    assert!(
        c32_settings(&m).prompt_edit,
        "Enter opened the prompt editor for the displayed long CJK value"
    );
    assert_eq!(m.ai.input, extra, "the editor holds the full existing extra");
    assert_eq!(
        std::fs::read_to_string(&profile_path).unwrap(),
        before,
        "opening the editor wrote nothing"
    );
    // Esc cancels cleanly: edit closed, input
    // restored, file still byte-unchanged.
    press(&mut m, KeyCode::Esc);
    assert!(!c32_settings(&m).prompt_edit, "Esc cancelled the edit");
    assert!(m.ai.input.is_empty(), "the chat input was restored");
    assert_eq!(
        std::fs::read_to_string(&profile_path).unwrap(),
        before,
        "the cancelled opening changed nothing"
    );
}

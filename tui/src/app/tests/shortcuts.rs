use super::super::ai_panel::{AiEntry, SettingId, SETTING_ROWS};
use super::super::render::draw;
use super::*;
use crate::ai;
use crate::model::RowKind;
use crate::state::PersistedState;

// ---- C3.3A: registry-backed dispatch regression ----

#[test]
fn c33a_registry_resolves_and_dispatches_view_edit_and_ask_actions() {
    use crate::keybindings::{resolve_key_event, ActionId, Context};

    // View: case-distinct first/last actions resolve and dispatch.
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    assert_eq!(
        resolve_key_event(
            Context::CodeView,
            KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE),
        ),
        Some(ActionId::ViewSelectLast)
    );
    press(&mut m, KeyCode::Char('G'));
    assert_eq!(m.selected, m.rows.len() - 1);
    assert_eq!(
        resolve_key_event(
            Context::CodeView,
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
        ),
        Some(ActionId::ViewSelectFirst)
    );
    press(&mut m, KeyCode::Char('g'));
    assert_eq!(m.selected, 1, "first selectable row after the header");

    // Ctrl+C stays the fixed view no-op; plain c resolves to compact.
    assert_eq!(
        resolve_key_event(
            Context::CodeView,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        ),
        None
    );
    press_ctrl(&mut m, KeyCode::Char('c'));
    assert!(!m.compact);
    assert!(m.edit.is_none());
    press(&mut m, KeyCode::Char('c'));
    assert!(m.compact);

    // Ctrl+A resolves to outline selection ahead of plain a (ask).
    assert_eq!(
        resolve_key_event(
            Context::CodeView,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
        ),
        Some(ActionId::ViewSelectAllRows)
    );
    press_ctrl(&mut m, KeyCode::Char('a'));
    assert_eq!(m.view_selection_range(), Some((1, 7)));
    assert!(!m.ai.open);
    press(&mut m, KeyCode::Esc);
    assert!(m.view_selection.is_none(), "Esc cleared the outline selection");

    // Section editor: undo and both redo shapes use registry actions.
    let (mut m, path) = temp_model("c33adispatch", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_some());
    press(&mut m, KeyCode::Char('x'));
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "xfn a() {");
    assert_eq!(
        resolve_key_event(
            Context::SectionEditor,
            KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL),
        ),
        Some(ActionId::EditUndo)
    );
    press_ctrl(&mut m, KeyCode::Char('z'));
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "fn a() {");
    assert_eq!(
        resolve_key_event(
            Context::SectionEditor,
            KeyEvent::new(
                KeyCode::Char('Z'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
        ),
        Some(ActionId::EditRedo)
    );
    press_ctrl_shift(&mut m, KeyCode::Char('Z'));
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "xfn a() {");
    std::fs::remove_file(&path).expect("temp file is cleaned up");

    // Ask panel: Ctrl+P toggles the selector; Esc closes the panel.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    assert_eq!(
        resolve_key_event(
            Context::AskPanel,
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
        ),
        Some(ActionId::AskToggleProvider)
    );
    press_ctrl(&mut m, KeyCode::Char('p'));
    assert!(m.ai.dropdown.is_some());
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.dropdown.is_none());
    assert_eq!(
        resolve_key_event(
            Context::AskPanel,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        ),
        Some(ActionId::AskClose)
    );
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.open);
}

// ---- C3.3B: full-viewport keyboard shortcut grid ----

fn press_question(m: &mut Model) {
    let quit = m.handle_key(KeyEvent::new(
        KeyCode::Char('?'),
        KeyModifiers::SHIFT,
    ));
    assert!(!quit, "? must not quit");
}

fn press_shift_slash(m: &mut Model) {
    let quit = m.handle_key(KeyEvent::new(
        KeyCode::Char('/'),
        KeyModifiers::SHIFT,
    ));
    assert!(!quit, "Shift+/ must not quit");
}

fn c33b_overlay(m: &Model) -> &crate::app::shortcut_grid::ShortcutOverlay {
    m.shortcut_grid
        .as_ref()
        .expect("the shortcut grid overlay is open")
}

fn c33b_overlay_select(m: &mut Model, idx: usize) {
    m.shortcut_grid.as_mut().unwrap().select_for_test(idx);
}

fn mouse_event(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

#[test]
fn c33b_question_mark_and_settings_command_open_the_overlay() {
    // Both entry points open the same overlay.
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    let _ = c31_e3_draw(&mut m, 80, 24);
    press_question(&mut m);
    assert!(m.shortcut_grid.is_some(), "? opened the shortcut grid");
    assert_eq!(c33b_overlay(&m).selected_index(), 0);
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none(), "Esc closed the grid");
    // The Shift+/ event shape also opens it.
    press_shift_slash(&mut m);
    assert!(m.shortcut_grid.is_some());
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none());

    // /settings/keyboard opens the same overlay over the settings view.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings/keyboard");
    assert!(m.shortcut_grid.is_some(), "/settings/keyboard opened the grid");
    assert!(m.ai.settings.is_some(), "settings state stands underneath");
    assert_eq!(
        SETTING_ROWS[c32_settings(&m).selected],
        SettingId::Keyboard
    );
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none(), "Esc closed the grid");
    assert!(m.ai.settings.is_some(), "settings restored");
}

#[test]
fn c33b_overlay_closes_and_restores_previous_view_state() {
    // A code-view selection survives opening and closing the overlay.
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    press_shift(&mut m, KeyCode::Down);
    let sel_before = m.view_selection_range();
    assert_eq!(sel_before, Some((1, 7)));
    let selected_before = m.selected;
    press_question(&mut m);
    assert!(m.shortcut_grid.is_some());
    assert_eq!(m.view_selection_range(), sel_before, "selection preserved while open");
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none());
    assert_eq!(m.view_selection_range(), sel_before, "selection preserved after close");
    assert_eq!(m.selected, selected_before, "cursor row preserved");
    // The underlying view is drawn again.
    let lines = draw_text(&mut m, 80, 24);
    assert!(lines.iter().any(|l| l.contains("fn a()")), "document view restored");

    // A settings view keeps its selection and conversation state.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings");
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Down);
    assert_eq!(c32_settings(&m).selected, 2);
    m.ai.entries.push(AiEntry::Notice("kept".to_string()));
    press_question(&mut m);
    assert!(m.shortcut_grid.is_some());
    assert!(m.ai.settings.is_some());
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none());
    assert!(m.ai.open, "panel stays open");
    assert!(m.ai.settings.is_some(), "settings view restored");
    assert_eq!(c32_settings(&m).selected, 2, "settings selection preserved");
    assert!(
        m.ai.entries.iter().any(|e| matches!(e, AiEntry::Notice(s) if s == "kept")),
        "conversation state preserved"
    );
}

#[test]
fn c33b_question_mark_respects_text_input_ownership() {
    // AI panel chat input owns '?'.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    type_text(&mut m, "what");
    press_question(&mut m);
    assert!(m.shortcut_grid.is_none(), "? did not open the overlay from chat input");
    assert_eq!(m.ai.input, "what?", "? inserted into the chat input");

    // Section editor buffer owns '?'.
    let (mut m, path) = temp_model("c33bqedit", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_some());
    press_question(&mut m);
    assert!(m.shortcut_grid.is_none(), "? did not open the overlay from edit mode");
    assert!(
        m.edit.as_ref().unwrap().lines[0].text.contains('?'),
        "? inserted into the edit buffer"
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");

    // Find bar query owns '?'.
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    let _ = c31_e3_draw(&mut m, 80, 24);
    press(&mut m, KeyCode::Char('/'));
    assert!(m.search.bar_open, "find bar opened");
    press_question(&mut m);
    assert!(m.shortcut_grid.is_none(), "? did not open the overlay from find bar");
    assert_eq!(m.search.query, "?", "? inserted into the find query");
}

#[test]
fn c33b_spatial_navigation_walks_rows_incomplete_rows_and_groups() {
    let mut m = two_root_model();
    let _ = c31_e3_draw(&mut m, 80, 24);
    press_question(&mut m);
    let _ = c31_e3_draw(&mut m, 80, 24);
    let rects: Vec<Rect> = c33b_overlay(&m).content_tile_rects().to_vec();
    assert!(rects.len() >= 10, "grid has tiles");
    let same_row = |a: Rect, b: Rect| a.y == b.y;
    let row0: Vec<usize> = (0..rects.len())
        .filter(|&i| same_row(rects[i], rects[0]))
        .collect();
    assert!(row0.len() >= 2, "first row has multiple tiles: {row0:?}");
    assert_eq!(row0[0], 0);
    press(&mut m, KeyCode::Right);
    assert_eq!(c33b_overlay(&m).selected_index(), 1);
    assert_eq!(rects[1].x, rects[0].x + rects[0].width + 1);
    for _ in 1..row0.len() {
        press(&mut m, KeyCode::Right);
    }
    let end = *row0.last().unwrap();
    assert_eq!(c33b_overlay(&m).selected_index(), end);
    press(&mut m, KeyCode::Right);
    assert_eq!(c33b_overlay(&m).selected_index(), end, "Right clamps at the row end");
    press(&mut m, KeyCode::Left);
    assert_eq!(c33b_overlay(&m).selected_index(), row0[row0.len() - 2]);
    // Down moves to a lower tile row; Up returns.
    let before = c33b_overlay(&m).selected_index();
    press(&mut m, KeyCode::Down);
    let down = c33b_overlay(&m).selected_index();
    assert!(rects[down].y > rects[before].y, "Down moves to a lower row");
    press(&mut m, KeyCode::Up);
    assert_eq!(c33b_overlay(&m).selected_index(), before);
    // The Navigation group's final tile is the end of an incomplete
    // row; Right clamps there and Down crosses into the next group.
    let nav_count = c33b_overlay(&m).groups()[0].tiles.len();
    assert!(nav_count > 1);
    c33b_overlay_select(&mut m, nav_count - 1);
    let _ = c31_e3_draw(&mut m, 80, 24);
    assert_eq!(c33b_overlay(&m).selected_index(), nav_count - 1);
    let last = rects[nav_count - 1];
    press(&mut m, KeyCode::Right);
    assert_eq!(
        c33b_overlay(&m).selected_index(),
        nav_count - 1,
        "incomplete row clamps Right"
    );
    press(&mut m, KeyCode::Down);
    let next = c33b_overlay(&m).selected_index();
    assert!(next >= nav_count, "Down crossed into the next group");
    assert!(rects[next].y > last.y, "next group sits below");
}

#[test]
fn c33b_navigation_keeps_selected_tile_visible_and_scrolls() {
    let mut m = two_root_model();
    let _ = c31_e3_draw(&mut m, 80, 12);
    press_question(&mut m);
    let _ = c31_e3_draw(&mut m, 80, 12);
    let total = c33b_overlay(&m).tile_count();
    assert!(total > 10);
    for _ in 0..8 {
        press(&mut m, KeyCode::Down);
    }
    let selected = c33b_overlay(&m).selected_index();
    assert!(c33b_overlay(&m).scroll_offset() > 0, "overflow scrolled");
    let drawn = c31_e3_draw(&mut m, 80, 12);
    let hits = c33b_overlay(&m).drawn_hits();
    assert!(
        hits.iter().any(|(_, idx)| *idx == selected),
        "selected tile is drawn: selected={selected} hits={hits:?}"
    );
    let tile = c33b_overlay(&m).selected_tile().expect("selected tile");
    // The selected tile's label is visible in the viewport (possibly
    // truncated to the tile width).
    let flat = c31_e2_squash(&drawn);
    let label_tail: String = tile.label.chars().take(10).collect();
    assert!(
        flat.contains(&label_tail),
        "selected label {label_tail:?} visible in frame:\n{}",
        drawn.join("\n")
    );
}

#[test]
fn c33b_mouse_click_selects_and_wheel_scrolls_without_leaking() {
    let mut m = two_root_model();
    let _ = c31_e3_draw(&mut m, 80, 24);
    let doc_selected = m.selected;
    press_question(&mut m);
    let _ = c31_e3_draw(&mut m, 80, 24);
    let doc_scroll = m.scroll;
    let hits = c33b_overlay(&m).drawn_hits().to_vec();
    let (rect, idx) = hits
        .iter()
        .copied()
        .find(|&(_, idx)| idx != 0)
        .expect("a non-selected visible tile");
    m.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        rect.x + 1,
        rect.y + 1,
    ));
    assert_eq!(c33b_overlay(&m).selected_index(), idx, "click selected the tile");
    assert_eq!(m.selected, doc_selected, "document selection untouched");
    // Wheel scrolls the overlay, not the document behind it.
    let before = c33b_overlay(&m).scroll_offset();
    m.handle_mouse(mouse_event(MouseEventKind::ScrollDown, rect.x + 1, rect.y + 1));
    let after = c33b_overlay(&m).scroll_offset();
    assert!(after > before, "wheel scrolled down: {before} -> {after}");
    assert_eq!(m.scroll, doc_scroll, "document scroll untouched");
    m.handle_mouse(mouse_event(MouseEventKind::ScrollUp, rect.x + 1, rect.y + 1));
    assert_eq!(c33b_overlay(&m).scroll_offset(), before, "wheel scrolled back");
    // A click outside every drawn tile changes nothing.
    let current = c33b_overlay(&m).selected_index();
    m.handle_mouse(mouse_event(MouseEventKind::Down(MouseButton::Left), 0, 0));
    assert_eq!(c33b_overlay(&m).selected_index(), current);
}

#[test]
fn c33b_resize_reflows_columns_and_keeps_selection_visible() {
    let mut m = two_root_model();
    let _ = c31_e3_draw(&mut m, 80, 24);
    press_question(&mut m);
    let _ = c31_e3_draw(&mut m, 80, 24);
    let wide_rects = c33b_overlay(&m).content_tile_rects().to_vec();
    for _ in 0..9 {
        press(&mut m, KeyCode::Down);
    }
    let selected = c33b_overlay(&m).selected_index();
    assert!(selected > 0);
    // Narrow terminal: fewer columns, same selection.
    let drawn = c31_e3_draw(&mut m, 40, 10);
    assert_eq!(c33b_overlay(&m).selected_index(), selected);
    let narrow_rects = c33b_overlay(&m).content_tile_rects().to_vec();
    let wide_xs: std::collections::BTreeSet<u16> = wide_rects.iter().map(|r| r.x).collect();
    let narrow_xs: std::collections::BTreeSet<u16> = narrow_rects.iter().map(|r| r.x).collect();
    assert!(
        narrow_xs.len() < wide_xs.len(),
        "narrow layout uses fewer columns: {} vs {}",
        narrow_xs.len(),
        wide_xs.len()
    );
    assert!(
        narrow_rects[2].y > wide_rects[2].y,
        "narrow layout wraps to more rows"
    );
    let hits = c33b_overlay(&m).drawn_hits();
    assert!(
        hits.iter().any(|(_, idx)| *idx == selected),
        "selected tile remains visible after resize"
    );
    assert!(drawn.iter().any(|l| l.contains("shortcuts")), "footer drawn at 40 wide");
    // Very narrow and short dimensions must not panic or lose the overlay.
    for (w, h) in [(20u16, 10u16), (10, 6), (4, 3)] {
        let lines = c31_e3_draw(&mut m, w, h);
        assert!(!lines.is_empty() && lines.len() <= h as usize);
        assert!(m.shortcut_grid.is_some(), "overlay survives {w}x{h}");
        assert_eq!(c33b_overlay(&m).selected_index(), selected);
    }
    // Back to a wide size: layout and hit geometry recompute.
    let _ = c31_e3_draw(&mut m, 80, 24);
    let wide_again = c33b_overlay(&m).content_tile_rects().to_vec();
    assert_eq!(wide_again[0].width, wide_rects[0].width);
}

#[test]
fn c33b_overlay_isolates_input_from_underlying_view_and_panel() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    let _ = c31_e3_draw(&mut m, 80, 24);
    let selected = m.selected;
    let compact = m.compact;
    let expanded = m.expanded.clone();
    press_question(&mut m);
    let theme = m.theme_set.active();
    for key in [
        KeyCode::Char('q'),
        KeyCode::Char('c'),
        KeyCode::Char('m'),
        KeyCode::Char('t'),
        KeyCode::Char('a'),
        KeyCode::Char('/'),
        KeyCode::Delete,
    ] {
        let quit = m.handle_key(KeyEvent::new(key, KeyModifiers::NONE));
        assert!(!quit, "{key:?} while overlay open must not quit");
        assert!(m.shortcut_grid.is_some(), "{key:?} must not close the overlay");
        if key == KeyCode::Char('/') {
            // `/` owns the filter; Esc clears the filter without
            // closing, so the following keys keep testing the grid.
            press(&mut m, KeyCode::Esc);
        }
    }
    let quit = m.handle_key(KeyEvent::new(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL,
    ));
    assert!(!quit);
    assert_eq!(m.selected, selected, "document selection untouched");
    assert_eq!(m.compact, compact, "compact untouched");
    assert_eq!(m.expanded, expanded, "fold state untouched");
    assert_eq!(m.theme_set.active(), theme, "theme untouched");
    assert!(!m.ai.open, "ask panel not opened");
    assert!(!m.search.bar_open, "find bar not opened");
    assert!(m.edit.is_none(), "edit mode not entered");
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none());
    // Existing keyboard dispatch still works after the overlay closes.
    press(&mut m, KeyCode::Char('c'));
    assert!(m.compact, "compact toggle dispatch preserved");
    press(&mut m, KeyCode::Char('g'));
    assert_eq!(m.selected, 1, "first-row navigation dispatch preserved");

    // With the AI panel open underneath, overlay keys never reach the
    // chat input or command state.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings");
    m.ai.input = "draft".to_string();
    m.ai.input_cursor = 5;
    press_question(&mut m);
    assert!(m.shortcut_grid.is_some(), "? opened the grid over settings");
    let input_before = m.ai.input.clone();
    let settings_selected = c32_settings(&m).selected;
    type_text(&mut m, "xyz");
    assert_eq!(m.ai.input, input_before, "chat input untouched by overlay keys");
    assert_eq!(c32_settings(&m).selected, settings_selected, "settings untouched");
    press(&mut m, KeyCode::Enter);
    assert_eq!(m.ai.input, input_before, "Enter capture did not leak into chat input");
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_some(), "Esc cancelled capture only");
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none());
    assert!(m.ai.settings.is_some());
    assert_eq!(m.ai.input, input_before, "chat draft preserved after close");
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.settings.is_none());
    assert!(m.ai.open);
    assert_eq!(m.ai.input, input_before, "chat draft preserved in panel");
}

#[test]
fn c33b_grid_content_is_derived_from_the_registry() {
    let mut m = two_root_model();
    let _ = c31_e3_draw(&mut m, 120, 50);
    press_question(&mut m);
    let overlay = c33b_overlay(&m);
    let expected = crate::keybindings::grid_groups();
    assert_eq!(
        overlay.groups().len(),
        expected.len(),
        "group count from registry"
    );
    for (got, want) in overlay.groups().iter().zip(expected.iter()) {
        assert_eq!(got.group, want.group);
        assert_eq!(got.tiles.len(), want.tiles.len());
        for (gt, wt) in got.tiles.iter().zip(want.tiles.iter()) {
            assert_eq!(gt, wt, "tile matches registry metadata");
        }
    }
    assert!(
        overlay.groups().iter().all(|g| g.tiles.iter().all(|t| t.configurable)),
        "only configurable shortcuts are shown"
    );
    assert!(
        !overlay.groups().iter().any(|g| matches!(
            g.group,
            crate::keybindings::ShortcutGroup::Modal
                | crate::keybindings::ShortcutGroup::TextEntry
                | crate::keybindings::ShortcutGroup::Confirmation
        )),
        "empty reserved-only groups are omitted"
    );
    // Rendered frame shows group headings, concise action names and
    // keys only (no repeated context or fixed prefix).
    let mut m = two_root_model();
    let _ = c31_e3_draw(&mut m, 120, 50);
    press_question(&mut m);
    let quit_idx = c33b_overlay(&m)
        .groups()
        .iter()
        .flat_map(|g| g.tiles.iter())
        .position(|t| t.label == "Quit")
        .expect("quit tile exists");
    c33b_overlay_select(&mut m, quit_idx);
    let drawn = c31_e3_draw(&mut m, 120, 50);
    let flat = c31_e2_squash(&drawn);
    assert!(flat.contains("Quit"), "action label rendered: {flat}");
    assert!(flat.contains("q / Esc"), "registry keys rendered");
    assert!(flat.contains("View"), "quit tile's group heading rendered");
    assert!(!flat.contains("send the message"), "reserved tile hidden");
    assert!(!flat.contains("Text entry"), "reserved-only group hidden");
    assert!(!flat.contains("fixed ·"), "fixed prefix removed from tiles");
    assert!(!flat.contains("· code view"), "context suffix removed from tiles");
}

#[test]
fn c33b_overlay_preserves_session_title_and_panel_presentation() {
    let url = ai_stub(vec![ai_sse(&["Answer."])]);
    let mut m = two_root_model();
    open_ai(&mut m, &url);
    let id = m.ai.session.id().to_string();
    let short = crate::app::ai_panel::short_session_id(&id);
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(m.ai.session.title(), Some("What does a do?"));
    let before = c31_e3_draw(&mut m, 80, 24);
    let before_flat = c31_e2_squash(&before);
    assert!(before_flat.contains(&short), "session id in panel chrome before");
    assert!(before_flat.contains("What does a do?"), "title in panel chrome before");

    // /settings/keyboard opens the grid over the panel/settings.
    c31_run(&mut m, "/settings/keyboard");
    assert!(m.shortcut_grid.is_some());
    let overlay_drawn = c31_e3_draw(&mut m, 80, 24);
    let overlay_flat = c31_e2_squash(&overlay_drawn);
    assert!(overlay_flat.contains("shortcuts"), "overlay footer rendered");
    assert!(
        overlay_flat.contains("Navigation"),
        "overlay grid rendered instead of the panel"
    );
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none());
    assert!(m.ai.settings.is_some());
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.settings.is_none());
    assert!(m.ai.open);
    let after = c31_e3_draw(&mut m, 80, 24);
    let after_flat = c31_e2_squash(&after);
    assert!(after_flat.contains(&short), "session id preserved after close");
    assert!(after_flat.contains("What does a do?"), "title preserved after close");
    assert_eq!(m.ai.session.id(), id, "native session identity preserved");
}

// ---- C3.3 final UI: shortcut grid refinement and keyword filter ----

#[test]
fn c33d_shortcut_grid_shows_configurable_concise_tiles_and_spacing() {
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;
    use ratatui::Terminal;
    let mut m = two_root_model();
    let _ = c31_e3_draw(&mut m, 120, 50);
    press_question(&mut m);
    let drawn = c31_e3_draw(&mut m, 120, 50);
    let flat = c31_e2_squash(&drawn);
    assert!(flat.contains("Quit"), "{flat}");
    assert!(flat.contains("q / Esc"), "{flat}");
    assert!(flat.contains("/ filter"), "filter documented in footer: {flat}");
    assert!(!flat.contains("fixed ·"), "reserved prefix hidden: {flat}");
    assert!(!flat.contains("send the message"), "reserved tiles hidden: {flat}");
    assert!(!flat.contains("Text entry"), "empty group omitted: {flat}");
    assert!(!flat.contains("· code view"), "context suffix removed: {flat}");

    let rects = c33b_overlay(&m).content_tile_rects().to_vec();
    assert!(rects.len() > 2);
    // One terminal cell horizontal gap between tiles.
    let row0_len = rects.iter().take_while(|r| r.y == rects[0].y).count();
    assert!(row0_len >= 2);
    assert_eq!(rects[1].x, rects[0].x + rects[0].width + 1);
    // One terminal cell vertical gap between tile rows in the group.
    let next_row = rects
        .iter()
        .take(c33b_overlay(&m).groups()[0].tiles.len())
        .find(|r| r.x == rects[0].x && r.y > rects[0].y)
        .expect("second tile row in the first group");
    assert_eq!(
        next_row.y,
        rects[0].y + rects[0].height + 1,
        "vertical tile gap is one cell"
    );
    // Tile styles: action name white, keybinding dark gray, selected
    // border white, inactive border dark gray, no filled selection.
    let mut terminal = Terminal::new(TestBackend::new(120, 50)).expect("test terminal");
    terminal.draw(|f| draw(f, &mut m)).expect("draw succeeds");
    let buffer = terminal.backend().buffer();
    let hits = c33b_overlay(&m).drawn_hits().to_vec();
    let selected_rect = hits.iter().find(|(_, i)| *i == 0).expect("selected tile").0;
    let other_rect = hits.iter().find(|(_, i)| *i != 0).expect("other tile").0;
    let selected_border = &buffer[(selected_rect.x, selected_rect.y)];
    assert_eq!(selected_border.fg, Color::White);
    let other_border = &buffer[(other_rect.x, other_rect.y)];
    assert_eq!(other_border.fg, Color::DarkGray);
    // Find a non-space label cell and a non-space key cell.
    let tile = &c33b_overlay(&m).selected_tile().unwrap();
    let mut label_cell = None;
    let mut keys_cell = None;
    for x in (selected_rect.x + 1)..(selected_rect.x + selected_rect.width - 1) {
        let lc = &buffer[(x, selected_rect.y + 1)];
        if lc.symbol() != " " && label_cell.is_none() {
            label_cell = Some(lc.clone());
        }
        let kc = &buffer[(x, selected_rect.y + 2)];
        if kc.symbol() != " " && keys_cell.is_none() {
            keys_cell = Some(kc.clone());
        }
    }
    let label_cell = label_cell.expect("label glyph");
    assert_eq!(label_cell.fg, Color::White);
    assert_eq!(keys_cell.expect("key glyph").fg, Color::DarkGray);
    assert_eq!(label_cell.bg, Color::Reset, "no filled selection");
    assert!(tile.configurable);
}

#[test]
fn c33d_shortcut_filter_matches_names_keys_groups_and_reflows() {
    use crate::keybindings::{ActionId, Context, InputKey, Key, Modifiers};
    let mut m = two_root_model();
    let (dir, _path) = c33c_state_path(&mut m, "filter");
    c33c_open_grid(&mut m);
    // `/` activates the compact filter and owns the keyboard.
    press(&mut m, KeyCode::Char('/'));
    assert!(c33b_overlay(&m).filter_active());
    type_text(&mut m, "theme");
    assert_eq!(c33b_overlay(&m).filter_text(), "theme");
    assert_eq!(c33b_overlay(&m).tile_count(), 1, "only matching tiles remain");
    assert_eq!(
        c33b_overlay(&m).groups().iter().map(|g| g.group).collect::<Vec<_>>(),
        vec![crate::keybindings::ShortcutGroup::View],
        "non-matching groups hidden"
    );
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let flat = c31_e2_squash(&drawn);
    assert!(flat.contains("filter: theme"), "{flat}");
    assert!(flat.contains("Theme"), "{flat}");
    assert!(!flat.contains("Navigation"), "empty group hidden: {flat}");
    assert!(!flat.contains("Quit"), "non-matching tile hidden: {flat}");
    // Enter exits filter editing without losing the filter; filtering
    // reflows the remaining tiles into the grid layout.
    let rects = c33b_overlay(&m).content_tile_rects().to_vec();
    assert_eq!(rects.len(), 1);
    press(&mut m, KeyCode::Enter);
    assert!(!c33b_overlay(&m).filter_active());
    assert_eq!(c33b_overlay(&m).filter_text(), "theme");
    // Rebind within the filtered results.
    press(&mut m, KeyCode::Enter);
    assert!(c33b_overlay(&m).capture_active(), "Enter rebinds filtered tile");
    press(&mut m, KeyCode::Char('z'));
    assert_eq!(
        m.keybindings.resolve(
            Context::CodeView,
            &InputKey::new(Key::Char('z'), Modifiers::NONE)
        ),
        Some(ActionId::ViewCycleTheme)
    );
    let tile = c33b_overlay(&m).selected_tile().expect("theme tile");
    assert_eq!(tile.label, "Theme");
    assert_eq!(tile.keys, "z");
    // Filter still applies after the refresh.
    assert_eq!(c33b_overlay(&m).tile_count(), 1);
    // Esc clears the filter before closing the grid.
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_some(), "Esc cleared the filter only");
    assert_eq!(c33b_overlay(&m).filter_text(), "");
    assert!(c33b_overlay(&m).tile_count() > 10, "all tiles restored");
    let selected = c33b_overlay(&m).selected_index();
    assert!(selected < c33b_overlay(&m).tile_count());
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none(), "second Esc closes the grid");
    std::fs::remove_dir_all(&dir).ok();

    // Key, group-name and case-insensitive matching.
    let mut m = two_root_model();
    c33c_open_grid(&mut m);
    let set_query = |m: &mut Model, q: &str| {
        press(m, KeyCode::Char('/'));
        type_text(m, q);
        let labels: Vec<String> = c33b_overlay(m)
            .groups()
            .iter()
            .flat_map(|g| g.tiles.iter().map(|t| t.label.to_string()))
            .collect();
        let _ = c33b_overlay(m).selected_tile().map(|t| t.label);
        // clear filter and return to grid navigation for the next query
        press(m, KeyCode::Esc);
        assert!(m.shortcut_grid.is_some());
        labels
    };
    let by_key = set_query(&mut m, "CTRL+Z");
    assert!(by_key.iter().any(|l| l == "Undo"), "{by_key:?}");
    let by_group = set_query(&mut m, "clipboard");
    assert!(by_group.contains(&"Copy".to_string()), "{by_group:?}");
    assert!(by_group.contains(&"Cut".to_string()), "{by_group:?}");
    let by_name = set_query(&mut m, "SAVE");
    assert!(by_name.contains(&"Save".to_string()), "{by_name:?}");
    press(&mut m, KeyCode::Esc);
}

#[test]
fn c33d_shortcut_filter_selection_validity_no_results_and_input_ownership() {
    use crate::keybindings::ActionId;
    let mut m = two_root_model();
    let (dir, _path) = c33c_state_path(&mut m, "filter-input");
    c33c_open_grid(&mut m);
    let total = c33b_overlay(&m).tile_count();
    c33b_overlay_select(&mut m, total - 1);
    let _ = c31_e3_draw(&mut m, 80, 24);
    // Filter results shrink; selection stays valid and visible.
    press(&mut m, KeyCode::Char('/'));
    type_text(&mut m, "quit");
    assert_eq!(c33b_overlay(&m).selected_index(), 0);
    let _ = c31_e3_draw(&mut m, 80, 24);
    let hits = c33b_overlay(&m).drawn_hits().to_vec();
    assert!(hits.iter().any(|(_, idx)| *idx == 0), "selected tile visible");
    press(&mut m, KeyCode::Esc);
    assert_eq!(c33b_overlay(&m).filter_text(), "");
    assert!(c33b_overlay(&m).selected_index() < c33b_overlay(&m).tile_count());
    // While filter editing, keys never trigger grid commands, capture
    // or underlying application shortcuts.
    let selected_before = m.selected;
    let compact_before = m.compact;
    let theme_before = m.theme_set.active();
    let view_before = m.view;
    press(&mut m, KeyCode::Char('/'));
    for key in [
        KeyCode::Char('r'),
        KeyCode::Char('R'),
        KeyCode::Char('q'),
        KeyCode::Char('c'),
        KeyCode::Char('t'),
        KeyCode::Char('a'),
    ] {
        let quit = m.handle_key(KeyEvent::new(key, KeyModifiers::NONE));
        assert!(!quit, "{key:?} while filtering must not quit");
        assert!(m.shortcut_grid.is_some());
        assert!(!c33b_overlay(&m).capture_active());
    }
    assert!(c33b_overlay(&m).filter_active());
    assert_eq!(
        c33b_overlay(&m).filter_text(),
        "rRqcta",
        "printable keys belong to the filter"
    );
    assert_eq!(m.selected, selected_before);
    assert_eq!(m.compact, compact_before);
    assert_eq!(m.theme_set.active(), theme_before);
    assert_eq!(m.view, view_before);
    assert!(!m.ai.open && !m.search.bar_open && m.edit.is_none());
    // Enter exits filter editing only — it does not start capture.
    press(&mut m, KeyCode::Enter);
    assert!(!c33b_overlay(&m).filter_active());
    assert!(!c33b_overlay(&m).capture_active());
    // No-results state: compact message, no valid tile, safe fallback.
    press(&mut m, KeyCode::Char('/'));
    type_text(&mut m, "zzzz");
    press(&mut m, KeyCode::Enter);
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let flat = c31_e2_squash(&drawn);
    assert_eq!(c33b_overlay(&m).tile_count(), 0);
    assert!(flat.contains("no shortcuts match"), "{flat}");
    press(&mut m, KeyCode::Enter);
    assert!(!c33b_overlay(&m).capture_active(), "no capture with no results");
    press(&mut m, KeyCode::Char('r'));
    assert!(!c33b_overlay(&m).capture_active());
    // Esc clears the filter, restoring all tiles; next Esc closes.
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_some());
    assert!(c33b_overlay(&m).tile_count() > 0);
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none());
    assert_eq!(
        m.keybindings.resolve(
            crate::keybindings::Context::CodeView,
            &crate::keybindings::InputKey::new(
                crate::keybindings::Key::Char('t'),
                crate::keybindings::Modifiers::NONE
            )
        ),
        Some(ActionId::ViewCycleTheme),
        "theme binding untouched by filter input"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ---- C3.3 final UI: chrome bar / Git bar visibility and shortcuts ----

#[test]
fn c33d_chrome_and_git_bars_toggle_persist_independently_and_reclaim_space() {
    let (dir, state_path) = state_home("c33d-bars");
    let (mut m, repo_dir, file) = l4c1_repo_model("c33d-bars");
    m.attach_state(Some(state_path.clone()), PersistedState::default(), false);
    let url = ai_stub(vec![]);
    open_ai_view(&mut m, &url);
    set_viewport_framed(&mut m, 80, 24, 0);
    m.term_size = (80, 24);
    m.area = Rect::new(0, 0, 80, 24);
    m.rebuild();
    assert!(m.chrome_bar_enabled, "chrome bar shown by default");
    assert!(m.repo_bar_enabled && m.repo_bar_shown(), "git bar shown by default");
    let height_full = m.desired_height();
    let panel_full = m.panel_rows();
    let _ = draw_text(&mut m, 80, 24);
    let content_full = m.content_height();
    let before = draw_text(&mut m, 80, 24);
    let before_flat = c31_e2_squash(&before);
    assert!(before_flat.contains("←/→ fold"), "shortcut strip renders: {before_flat}");
    assert!(before_flat.contains("ask ·"), "AI panel chrome still renders: {before_flat}");
    assert!(
        before.iter().any(|l| l.contains(&m.repo.as_ref().unwrap().name) && l.contains("Clean")),
        "git repository bar renders"
    );

    // Toggle the chrome bar strip through the existing settings interaction.
    c31_run(&mut m, "/settings/ui/chrome");
    assert_eq!(
        SETTING_ROWS[c32_settings(&m).selected],
        SettingId::ChromeBar,
        "/settings/ui/chrome focuses the chrome bar setting"
    );
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Right);
    assert!(!m.chrome_bar_enabled, "chrome bar hidden immediately");
    m.status = None;
    assert_eq!(m.panel_rows(), panel_full, "AI panel geometry unchanged");
    assert_eq!(m.desired_height(), height_full - 1, "shortcut strip row reclaimed");
    let _ = draw_text(&mut m, 80, 24);
    assert_eq!(m.content_height(), content_full + 1, "viewport reclaims the row");
    let state_text = std::fs::read_to_string(&state_path).unwrap();
    assert!(state_text.contains("chrome_bar = false"), "{state_text}");
    let after_chrome = draw_text(&mut m, 80, 24);
    let after_chrome_flat = c31_e2_squash(&after_chrome);
    assert!(!after_chrome_flat.contains("←/→ fold"), "hidden shortcut strip is not drawn: {after_chrome_flat}");
    assert!(after_chrome_flat.contains("ask ·"), "AI panel chrome is not hidden by chrome_bar: {after_chrome_flat}");
    assert!(
        after_chrome.iter().any(|l| l.contains(&m.repo.as_ref().unwrap().name) && l.contains("Clean")),
        "git repository bar stays visible independently"
    );

    // Toggle the Git repository bar independently.
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.settings.is_none());
    c31_run(&mut m, "/settings/ui/git");
    assert_eq!(
        SETTING_ROWS[c32_settings(&m).selected],
        SettingId::RepoBar,
        "/settings/ui/git focuses the git repository bar setting"
    );
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Right);
    assert!(!m.repo_bar_enabled, "git bar hidden immediately");
    assert!(!m.chrome_bar_enabled, "chrome bar remains independently hidden");
    m.status = None;
    assert_eq!(m.desired_height(), height_full - 2, "both hidden rows reclaimed");
    let _ = draw_text(&mut m, 80, 24);
    assert_eq!(m.content_height(), content_full + 2);
    let state_text = std::fs::read_to_string(&state_path).unwrap();
    assert!(state_text.contains("repo_bar = false"), "{state_text}");
    assert!(state_text.contains("chrome_bar = false"), "{state_text}");
    let both_hidden = draw_text(&mut m, 80, 24);
    assert!(
        !both_hidden.iter().any(|l| l.contains(&m.repo.as_ref().unwrap().name) && l.contains("Clean")),
        "hidden git repository bar is not drawn"
    );
    assert!(
        !c31_e2_squash(&both_hidden).contains("←/→ fold"),
        "shortcut strip stays hidden"
    );

    // Restore chrome only; the git bar stays independently off.
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.settings.is_none());
    c31_run(&mut m, "/settings/ui/chrome");
    c32_e1_present(&mut m);
    press(&mut m, KeyCode::Right);
    assert!(m.chrome_bar_enabled);
    assert!(!m.repo_bar_enabled);
    m.status = None;
    assert_eq!(m.desired_height(), height_full - 1);
    let state_text = std::fs::read_to_string(&state_path).unwrap();
    assert!(state_text.contains("chrome_bar = true"), "{state_text}");
    assert!(state_text.contains("repo_bar = false"), "{state_text}");
    let restored_chrome = draw_text(&mut m, 80, 24);
    let restored_flat = c31_e2_squash(&restored_chrome);
    assert!(restored_flat.contains("←/→ fold"), "restored shortcut strip drawn: {restored_flat}");
    assert!(!restored_chrome.iter().any(|l| l.contains(&m.repo.as_ref().unwrap().name) && l.contains("Clean")));

    // Restart: both preferences restore from editor-owned state.toml.
    let stored = crate::state::load_from_path(&state_path);
    assert_eq!(stored.chrome_bar, Some(true));
    assert_eq!(stored.repo_bar, Some(false));
    let mut m2 = l4c1_model_at(&file);
    m2.attach_state(Some(state_path.clone()), stored, false);
    m2.wait_for_repo_metadata();
    open_ai_view(&mut m2, &url);
    set_viewport_framed(&mut m2, 80, 24, 0);
    m2.term_size = (80, 24);
    m2.area = Rect::new(0, 0, 80, 24);
    m2.rebuild();
    assert!(m2.chrome_bar_enabled, "chrome bar preference restored");
    assert!(!m2.repo_bar_enabled, "git bar preference restored");
    assert_eq!(m2.desired_height(), height_full - 1);
    let restarted = draw_text(&mut m2, 80, 24);
    let restarted_flat = c31_e2_squash(&restarted);
    assert!(restarted_flat.contains("←/→ fold"), "restored shortcut strip drawn");
    assert!(restarted_flat.contains("ask ·"), "AI panel chrome unchanged");
    assert!(
        !restarted.iter().any(|l| l.contains(&m2.repo.as_ref().unwrap().name) && l.contains("Clean")),
        "restored hidden git bar not drawn"
    );
    assert!(!state_text.contains("profile"));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&repo_dir).ok();
}

#[test]
fn c33d_hidden_bars_keep_mouse_hit_testing_and_geometry_consistent() {
    let (dir, state_path) = state_home("c33d-mouse");
    let (mut m, repo_dir, _file) = l4c1_repo_model("c33d-mouse");
    m.attach_state(Some(state_path.clone()), PersistedState::default(), false);
    let url = ai_stub(vec![]);
    open_ai_view(&mut m, &url);
    set_viewport_framed(&mut m, 100, 24, 0);
    let _ = draw_text(&mut m, 100, 24);
    let height_full = m.desired_height();
    let content_full = m.content_height();
    // Hide only the shortcut strip; the AI panel chrome stays intact.
    m.toggle_chrome_bar();
    assert!(!m.chrome_bar_enabled);
    m.status = None;
    assert_eq!(m.desired_height(), height_full - 1);
    assert_eq!(m.content_height(), content_full + 1);
    let _ = draw_text(&mut m, 100, 24);
    let outer = m.ai.outer_rect.expect("panel drawn");
    let provider_span = m.ai.chip_provider_span.expect("chip span still recorded");
    m.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        provider_span.0,
        outer.y,
    ));
    m.handle_mouse(mouse_event(
        MouseEventKind::Up(MouseButton::Left),
        provider_span.0,
        outer.y,
    ));
    assert!(m.ai.dropdown.is_some(), "AI panel chrome chip still works");
    press(&mut m, KeyCode::Esc);
    assert!(m.ai.dropdown.is_none());
    // Both bars hidden: mouse row mapping follows the rendered layout.
    m.toggle_repo_bar();
    assert!(!m.repo_bar_enabled);
    m.status = None;
    assert_eq!(m.desired_height(), height_full - 2);
    let drawn = draw_text(&mut m, 100, 24);
    assert!(!c31_e2_squash(&drawn).contains("←/→ fold"), "shortcut strip hidden");
    let target_row = drawn
        .iter()
        .position(|line| line.contains("fn a()"))
        .expect("section row drawn") as u16;
    m.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        4,
        target_row,
    ));
    m.handle_mouse(mouse_event(
        MouseEventKind::Up(MouseButton::Left),
        4,
        target_row,
    ));
    let selected_row = drawn.iter().position(|l| l.contains("fn a()")).unwrap();
    assert!(
        matches!(m.rows[m.selected].kind, RowKind::Section { .. })
            && m.rows[m.selected].text.contains("fn a()"),
        "clicking the rendered row selects the matching outline row: selected={} row={:?}",
        m.selected,
        m.rows[m.selected].text
    );
    assert_eq!(selected_row, target_row as usize);
    let before_outer = m.ai.outer_rect.expect("panel drawn");
    let pos = (before_outer.x + 1, before_outer.y + 1);
    let doc_scroll = m.scroll;
    m.handle_mouse(mouse_event(MouseEventKind::ScrollUp, pos.0, pos.1));
    assert_eq!(m.scroll, doc_scroll, "panel wheel routed to transcript, not outline");
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&repo_dir).ok();
}

#[test]
fn c33d_visibility_shortcuts_start_unassigned_assign_persist_and_dispatch() {
    use crate::keybindings::{ActionId, Context, InputKey, Key, Modifiers};
    let mut m = two_root_model();
    let (dir, path) = c33c_state_path(&mut m, "bars-shortcuts");
    assert_eq!(
        m.keybindings.resolve(
            Context::CodeView,
            &InputKey::new(Key::Char('h'), Modifiers::ALT)
        ),
        None
    );
    c33c_open_grid(&mut m);
    let chrome_idx = c33c_overlay_tile_index(&m, "Chrome bar", "code view")
        .expect("Chrome bar shortcut tile exists");
    let git_idx = c33c_overlay_tile_index(&m, "Git bar", "code view")
        .expect("Git bar shortcut tile exists");
    for idx in [chrome_idx, git_idx] {
        c33b_overlay_select(&mut m, idx);
        let tile = c33b_overlay(&m).selected_tile().expect("selected tile");
        assert_eq!(tile.keys, "unassigned", "initially unassigned action");
        assert!(tile.configurable);
    }
    // Assign chrome bar -> Alt+H.
    c33b_overlay_select(&mut m, chrome_idx);
    press(&mut m, KeyCode::Enter);
    assert!(c33b_overlay(&m).capture_active());
    let quit = m.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::ALT));
    assert!(!quit);
    assert!(!c33b_overlay(&m).capture_active());
    assert_eq!(
        m.keybindings.resolve(
            Context::CodeView,
            &InputKey::new(Key::Char('h'), Modifiers::ALT)
        ),
        Some(ActionId::ViewToggleChromeBar)
    );
    let tile = c33b_overlay(&m)
        .groups()
        .iter()
        .flat_map(|g| g.tiles.iter())
        .find(|t| t.label == "Chrome bar")
        .unwrap();
    assert_eq!(tile.keys, "Alt+H", "displayed binding updated");
    // Assign git bar -> Alt+J.
    c33b_overlay_select(&mut m, git_idx);
    press(&mut m, KeyCode::Enter);
    m.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT));
    assert_eq!(
        m.keybindings.resolve(
            Context::CodeView,
            &InputKey::new(Key::Char('j'), Modifiers::ALT)
        ),
        Some(ActionId::ViewToggleGitBar)
    );
    // Conflicting assignment is rejected and leaves the slot unchanged.
    c33b_overlay_select(&mut m, git_idx);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('m'));
    assert!(c33b_overlay(&m).capture_active(), "conflict keeps capture active");
    assert!(
        c33b_overlay(&m).notice_text().unwrap_or("").contains("rejected"),
        "{:?}",
        c33b_overlay(&m).notice_text()
    );
    press(&mut m, KeyCode::Esc);
    assert_eq!(
        m.keybindings.resolve(
            Context::CodeView,
            &InputKey::new(Key::Char('j'), Modifiers::ALT)
        ),
        Some(ActionId::ViewToggleGitBar),
        "original assignment unchanged on rejection"
    );
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none());
    // Persisted representation stores only the overrides.
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("\"view.toggle_chrome_bar@unassigned\" = \"alt+h\""),
        "{text}"
    );
    assert!(
        text.contains("\"view.toggle_git_bar@unassigned\" = \"alt+j\""),
        "{text}"
    );
    // Dispatch works immediately in the plain view.
    assert!(m.chrome_bar_enabled && m.repo_bar_enabled);
    m.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::ALT));
    assert!(!m.chrome_bar_enabled, "Alt+H toggles the chrome bar");
    assert!(m.repo_bar_enabled, "git bar unaffected");
    m.status = None;
    assert!(!m.has_footer_row(), "shortcut strip hidden by assigned shortcut");
    m.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT));
    assert!(!m.repo_bar_enabled, "Alt+J toggles the git bar");
    assert_eq!(
        m.status.as_deref(),
        Some("repository bar: off"),
        "git bar toggle reports its status"
    );
    // Restart restores both assigned bindings and dispatch.
    let stored = crate::state::load_from_path(&path);
    let mut m2 = two_root_model();
    m2.attach_state(Some(path.clone()), stored, false);
    assert_eq!(
        m2.keybindings.resolve(
            Context::CodeView,
            &InputKey::new(Key::Char('h'), Modifiers::ALT)
        ),
        Some(ActionId::ViewToggleChromeBar)
    );
    assert_eq!(
        m2.keybindings.resolve(
            Context::CodeView,
            &InputKey::new(Key::Char('j'), Modifiers::ALT)
        ),
        Some(ActionId::ViewToggleGitBar)
    );
    assert!(!m2.chrome_bar_enabled && !m2.repo_bar_enabled, "hidden preferences persist");
    m2.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::ALT));
    assert!(m2.chrome_bar_enabled, "rebound chrome toggle dispatches after restart");
    m2.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT));
    assert!(m2.repo_bar_enabled, "rebound git toggle dispatches after restart");
    // Individual restore returns the slot to unassigned and removes the override.
    c33c_open_grid(&mut m2);
    c33c_select_tile(&mut m2, "Chrome bar", "code view");
    press(&mut m2, KeyCode::Char('r'));
    assert_eq!(
        m2.keybindings.resolve(
            Context::CodeView,
            &InputKey::new(Key::Char('h'), Modifiers::ALT)
        ),
        None,
        "restored action is unassigned again"
    );
    let tile = c33b_overlay(&m2)
        .groups()
        .iter()
        .flat_map(|g| g.tiles.iter())
        .find(|t| t.label == "Chrome bar")
        .unwrap();
    assert_eq!(tile.keys, "unassigned");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("view.toggle_chrome_bar@unassigned"), "{text}");
    assert!(text.contains("view.toggle_git_bar@unassigned"), "{text}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn c33d_ai_input_preview_removes_provider_model_metadata_and_preserves_feedback() {
    let url = ai_stub(vec![ai_sse(&["Answer."])]);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    open_ai_view(&mut m, &url);
    let preview = m.ai_preview();
    assert!(preview.starts_with("folded view · "), "{preview}");
    assert!(
        !preview.contains("stub")
            && !preview.contains("stub/model")
            && !preview.contains(" @ ")
            && !preview.contains('→'),
        "no provider/model metadata in the preview line: {preview}"
    );
    assert!(preview.contains("tokens"), "token preview preserved: {preview}");
    // Selection previews keep their functional segments without metadata.
    m.expanded.insert(vec![0]);
    m.rebuild();
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    let selection_preview = m.ai_preview();
    assert!(
        selection_preview.contains("selection · lines 2–3"),
        "{selection_preview}"
    );
    assert!(
        !selection_preview.contains("stub") && !selection_preview.contains(" @ "),
        "{selection_preview}"
    );
    // The AI panel chrome still carries provider/model, native session id,
    // title and streaming/credential status; only the input metadata is gone.
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let id = m.ai.session.id().to_string();
    let short = crate::app::ai_panel::short_session_id(&id);
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let flat = c31_e2_squash(&drawn);
    assert!(flat.contains(&short), "native session id preserved in chrome: {flat}");
    assert!(flat.contains("What does a do?"), "title preserved in chrome: {flat}");
    assert!(flat.contains("stub/model"), "provider/model preserved in chrome: {flat}");
    let follow_preview = m.ai_preview();
    assert!(follow_preview.starts_with("follow-up · "), "{follow_preview}");
    assert!(
        !follow_preview.contains("stub/model") && !follow_preview.contains(" @ "),
        "{follow_preview}"
    );
    // When the preview has no functional content (no config), its row is
    // reclaimed for the transcript.
    let url2 = ai_stub(vec![]);
    let mut with_preview = two_root_model();
    set_viewport(&mut with_preview, 80, 24, 0);
    open_ai_view(&mut with_preview, &url2);
    let _ = draw_text(&mut with_preview, 80, 24);
    assert!(!with_preview.ai_preview().is_empty());
    let mut without_preview = two_root_model();
    set_viewport(&mut without_preview, 80, 24, 0);
    without_preview.ai.open = true;
    assert!(without_preview.ai_preview().is_empty());
    let _ = draw_text(&mut without_preview, 80, 24);
    assert_eq!(
        without_preview.ai.last_visible,
        with_preview.ai.last_visible + 1,
        "empty preview reclaims its row for the transcript"
    );
}

// ---- C3.3C: effective bindings and rebinding ----

#[test]
fn c33c_c1_effective_keymap_drives_view_edit_and_ask_dispatch() {
    use crate::keybindings::{parse_chord, ActionId};
    // View: rebind theme cycle t -> z through the effective keymap; the
    // old key no longer cycles and the new one does immediately.
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.keybindings = m
        .keybindings
        .with_override("view.cycle_theme@t".to_string(), parse_chord("z").unwrap());
    let before = m.theme_set.active();
    press(&mut m, KeyCode::Char('t'));
    assert_eq!(m.theme_set.active(), before, "old t binding removed");
    press(&mut m, KeyCode::Char('z'));
    assert_ne!(m.theme_set.active(), before, "new z binding dispatches");

    // Outline-selection ask trigger follows the effective ViewOpenAsk
    // binding. The panel opens through the rebound key with the
    // selection target intact and the old key no longer triggers it.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    open_ai_view(&mut m, &url);
    m.ai.open = false;
    m.ai.target = None;
    m.ai.entries.clear();
    m.keybindings = m
        .keybindings
        .with_override("view.open_ask@a".to_string(), parse_chord("z").unwrap());
    press_shift(&mut m, KeyCode::Down);
    assert!(m.view_selection.is_some(), "outline selection exists");
    press(&mut m, KeyCode::Char('a'));
    assert!(!m.ai.open, "old a key no longer opens the panel");
    assert!(m.view_selection.is_none(), "old key cleared the selection as an unbound key");
    press_shift(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Char('z'));
    assert!(m.ai.open, "rebound ask key opens the panel");
    assert!(
        matches!(
            m.ai.target,
            Some(ai::Target {
                selection: true,
                ..
            })
        ),
        "selection target preserved after rebinding ask: {:?}",
        m.ai.target
    );

    // Edit: rebind save Ctrl+S -> Alt+S and verify the actual save path.
    let (mut m, path) = temp_model("c33c-save", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_some());
    m.keybindings = m
        .keybindings
        .with_override("editor.save@ctrl+s".to_string(), parse_chord("alt+s").unwrap());
    type_text(&mut m, "// saved via rebind\n");
    let quit = m.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::ALT));
    assert!(!quit);
    let disk = std::fs::read_to_string(&path).unwrap();
    assert!(disk.contains("saved via rebind"), "alt+s saved the buffer: {disk}");
    std::fs::remove_file(&path).ok();

    // Ask panel: rebinding AskScrollUp's Up slot removes Up while the
    // remaining slot set stays consistent, and the new key works.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    open_ai_view(&mut m, &url);
    m.keybindings = m.keybindings.with_override(
        "ask.scroll_up@up".to_string(),
        parse_chord("alt+u").unwrap(),
    );
    assert_eq!(
        m.keybindings.resolve(
            crate::keybindings::Context::AskPanel,
            &crate::keybindings::InputKey::from_key_event(KeyEvent::new(
                KeyCode::Up,
                KeyModifiers::NONE,
            ))
        ),
        None,
        "old Up binding removed for the rebound slot"
    );
    assert_eq!(
        m.keybindings.resolve(
            crate::keybindings::Context::AskPanel,
            &crate::keybindings::InputKey::from_key_event(KeyEvent::new(
                KeyCode::Char('u'),
                KeyModifiers::ALT,
            ))
        ),
        Some(ActionId::AskScrollUp)
    );
    m.keybindings = m
        .keybindings
        .without_override("ask.scroll_up@up");
    assert_eq!(
        m.keybindings.resolve(
            crate::keybindings::Context::AskPanel,
            &crate::keybindings::InputKey::from_key_event(KeyEvent::new(
                KeyCode::Up,
                KeyModifiers::NONE,
            ))
        ),
        Some(ActionId::AskScrollUp)
    );
}

fn c33c_overlay_tile_index(m: &Model, label: &str, context: &str) -> Option<usize> {
    let mut flat = 0usize;
    for group in c33b_overlay(m).groups() {
        for tile in &group.tiles {
            if tile.label == label && tile.context == context {
                return Some(flat);
            }
            flat += 1;
        }
    }
    None
}

fn c33c_state_path(m: &mut Model, tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "gev-c33c-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("state.toml");
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    (dir, path)
}

fn c33c_open_grid(m: &mut Model) {
    let _ = c31_e3_draw(m, 80, 24);
    press_question(m);
    assert!(m.shortcut_grid.is_some());
    let _ = c31_e3_draw(m, 80, 24);
}

fn c33c_select_tile(m: &mut Model, label: &str, context: &str) -> usize {
    let idx = c33c_overlay_tile_index(m, label, context)
        .unwrap_or_else(|| panic!("tile {label:?} ({context}) exists"));
    m.shortcut_grid.as_mut().unwrap().select_for_test(idx);
    let _ = c31_e3_draw(m, 80, 24);
    idx
}

#[test]
fn c33c_c2_capture_assignment_cancel_conflict_and_immediate_agreement() {
    use crate::keybindings::{ActionId, Context, InputKey};
    let mut m = two_root_model();
    let (dir, _path) = c33c_state_path(&mut m, "capture");
    c33c_open_grid(&mut m);
    c33c_select_tile(&mut m, "Theme", "code view");
    // Enter starts capture; the tile shows the compact Press key… hint.
    press(&mut m, KeyCode::Enter);
    assert!(c33b_overlay(&m).capture_active(), "Enter starts capture");
    let drawn = c31_e3_draw(&mut m, 80, 24);
    let flat = c31_e2_squash(&drawn);
    assert!(flat.contains("Press key…"), "capture indicator drawn: {flat}");
    assert!(
        c33b_overlay(&m).notice_text().unwrap_or("").contains("replacing t"),
        "notice identifies the binding being replaced"
    );
    // Esc cancels capture without changing anything; grid stays open.
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_some(), "Esc cancels capture, does not close grid");
    assert!(!c33b_overlay(&m).capture_active());
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(
            crate::keybindings::Key::Char('t'), crate::keybindings::Modifiers::NONE
        )),
        Some(ActionId::ViewCycleTheme),
        "cancelled capture leaves the binding unchanged"
    );
    // Valid assignment applies immediately and agrees with the grid.
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('z'));
    assert!(!c33b_overlay(&m).capture_active());
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(
            crate::keybindings::Key::Char('z'), crate::keybindings::Modifiers::NONE
        )),
        Some(ActionId::ViewCycleTheme)
    );
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(
            crate::keybindings::Key::Char('t'), crate::keybindings::Modifiers::NONE
        )),
        None,
        "replaced default removed"
    );
    let tile = c33b_overlay(&m)
        .groups()
        .iter()
        .flat_map(|g| g.tiles.iter())
        .find(|t| t.label == "Theme")
        .unwrap();
    assert_eq!(tile.keys, "z", "displayed binding updated immediately");
    let flat = c31_e2_squash(&c31_e3_draw(&mut m, 80, 24));
    assert!(flat.contains("Theme") && flat.contains("z"), "drawn grid shows new key: {flat}");
    // Conflict is rejected, stays in capture, names action and context,
    // and another key can be tried without reopening the editor.
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('m'));
    assert!(c33b_overlay(&m).capture_active(), "capture survives rejection");
    let notice = c33b_overlay(&m).notice_text().unwrap_or("").to_string();
    assert!(notice.contains("rejected"), "{notice}");
    assert!(notice.contains("Comments"), "{notice}");
    assert!(notice.contains("code view"), "{notice}");
    let flat = c31_e2_squash(&c31_e3_draw(&mut m, 80, 24));
    assert!(flat.contains("Comments"), "conflict notice visible: {flat}");
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(
            crate::keybindings::Key::Char('z'), crate::keybindings::Modifiers::NONE
        )),
        Some(ActionId::ViewCycleTheme),
        "original binding unchanged on rejection"
    );
    press(&mut m, KeyCode::Char('k'));
    assert!(!c33b_overlay(&m).capture_active(), "second key accepted after rejection");
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(
            crate::keybindings::Key::Char('k'), crate::keybindings::Modifiers::NONE
        )),
        Some(ActionId::ViewCycleTheme)
    );
    // Reserved/fixed controls are hidden from the grid entirely.
    assert!(
        c33c_overlay_tile_index(&m, "send the message", "ask panel").is_none(),
        "reserved controls are not shown as tiles"
    );
    // Open-grid key cannot be captured: '?' conflicts with the higher-
    // priority open control, so users cannot lock themselves out.
    c33c_select_tile(&mut m, "Theme", "code view");
    press(&mut m, KeyCode::Enter);
    press_question(&mut m);
    assert!(c33b_overlay(&m).capture_active());
    let notice = c33b_overlay(&m).notice_text().unwrap_or("").to_string();
    assert!(
        notice.contains("shortcut-grid open control") || notice.contains("open the shortcut grid"),
        "open key rejected: {notice}"
    );
    press(&mut m, KeyCode::Esc);
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none(), "Esc closes the grid after capture cancellation");
    // Dispatch through the rebound shortcut works immediately.
    let before = m.theme_set.active();
    press(&mut m, KeyCode::Char('k'));
    assert_ne!(m.theme_set.active(), before, "rebound key dispatches without restart");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn c33c_c2_double_click_alias_cycling_key_repeat_and_unsupported_keys() {
    use crossterm::event::{KeyEventKind, KeyEventState};
    use crate::keybindings::{ActionId, Context, InputKey, Key, Modifiers};
    let mut m = two_root_model();
    let (dir, _path) = c33c_state_path(&mut m, "double");
    c33c_open_grid(&mut m);
    // Single click selects but does not capture; a second quick click
    // on the same tile begins capture.
    let idx = c33c_select_tile(&mut m, "Find", "code view");
    let (rect, hit_idx) = c33b_overlay(&m)
        .drawn_hits()
        .iter()
        .copied()
        .find(|&(_, i)| i == idx)
        .expect("open-find tile drawn");
    assert_eq!(hit_idx, idx);
    m.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        rect.x + 1,
        rect.y + 1,
    ));
    assert!(!c33b_overlay(&m).capture_active(), "single click only selects");
    m.handle_mouse(mouse_event(
        MouseEventKind::Down(MouseButton::Left),
        rect.x + 1,
        rect.y + 1,
    ));
    assert!(c33b_overlay(&m).capture_active(), "double-click starts capture");
    // The open-find tile has two aliases: "/" and Ctrl+F. Tab cycles
    // which one is being replaced and the notice identifies it.
    assert_eq!(c33b_overlay(&m).capture_binding_index(), Some(0));
    press(&mut m, KeyCode::Tab);
    assert_eq!(c33b_overlay(&m).capture_binding_index(), Some(1));
    assert!(
        c33b_overlay(&m).notice_text().unwrap_or("").contains("replacing Ctrl+F"),
        "alias 2 identified: {:?}",
        c33b_overlay(&m).notice_text()
    );
    // Key repeat during capture does not assign; an unsupported key
    // reports and keeps capture active.
    let repeat = KeyEvent {
        code: KeyCode::Char('x'),
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Repeat,
        state: KeyEventState::NONE,
    };
    assert!(!m.handle_key(repeat));
    assert!(c33b_overlay(&m).capture_active(), "repeat ignored during capture");
    press(&mut m, KeyCode::F(5));
    assert!(c33b_overlay(&m).capture_active());
    assert!(
        c33b_overlay(&m).notice_text().unwrap_or("").contains("unsupported key"),
        "unsupported key explained"
    );
    // Rebind Ctrl+F slot to Alt+j; the "/" alias is preserved.
    let quit = m.handle_key(KeyEvent::new(
        KeyCode::Char('j'),
        KeyModifiers::ALT,
    ));
    assert!(!quit);
    assert!(!c33b_overlay(&m).capture_active());
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('j'), Modifiers::ALT)),
        Some(ActionId::ViewOpenFind)
    );
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('/'), Modifiers::NONE)),
        Some(ActionId::ViewOpenFind),
        "unrelated alias preserved"
    );
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('f'), Modifiers::CONTROL)),
        None,
        "replaced alias removed"
    );
    // Tab in normal mode cycles the selected binding target compactly.
    c33c_select_tile(&mut m, "Quit", "code view");
    press(&mut m, KeyCode::Tab);
    assert_eq!(c33b_overlay(&m).binding_index(), 1);
    assert!(
        c33b_overlay(&m).notice_text().unwrap_or("").contains("Esc"),
        "binding target identified by chord"
    );
    // Resize and small viewport while capturing stay safe.
    c33c_select_tile(&mut m, "Theme", "code view");
    press(&mut m, KeyCode::Enter);
    assert!(c33b_overlay(&m).capture_active());
    for (w, h) in [(40u16, 10u16), (10, 6), (4, 3), (80, 24)] {
        let lines = c31_e3_draw(&mut m, w, h);
        assert!(!lines.is_empty() && lines.len() <= h as usize);
        assert!(m.shortcut_grid.is_some());
    }
    press(&mut m, KeyCode::Esc);
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn c33c_c2_capture_isolates_underlying_document_and_panel_draft() {
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    let (dir, _path) = c33c_state_path(&mut m, "isolate");
    open_ai_view(&mut m, &url);
    c31_run(&mut m, "/settings/keyboard");
    m.ai.input = "draft".to_string();
    m.ai.input_cursor = 5;
    let settings_selected = c32_settings(&m).selected;
    let id = m.ai.session.id().to_string();
    let _ = c31_e3_draw(&mut m, 80, 24);
    assert!(m.shortcut_grid.is_some());
    c33c_select_tile(&mut m, "Theme", "code view");
    press(&mut m, KeyCode::Enter);
    assert!(c33b_overlay(&m).capture_active());
    // Captured keys never reach the chat input, settings, document or
    // panel behind the overlay.
    let theme = m.theme_set.active();
    let quit = m.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
    assert!(!quit);
    assert!(!c33b_overlay(&m).capture_active(), "x assigned to the theme slot");
    assert_eq!(m.ai.input, "draft", "chat draft untouched");
    assert_eq!(c32_settings(&m).selected, settings_selected, "settings unchanged");
    assert_eq!(m.ai.session.id(), id, "session identity unchanged");
    assert_eq!(m.theme_set.active(), theme, "underlying theme untouched");
    assert!(m.ai.open && m.ai.settings.is_some());
    // Another capture key that would be a view action if leaked.
    press(&mut m, KeyCode::Enter);
    let compact = m.compact;
    press(&mut m, KeyCode::Char('c'));
    assert_eq!(m.compact, compact, "captured c did not toggle compact");
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_some(), "Esc only cancelled capture");
    press(&mut m, KeyCode::Esc);
    assert!(m.shortcut_grid.is_none());
    assert!(m.ai.settings.is_some(), "settings restored");
    assert_eq!(m.ai.input, "draft", "draft preserved after close");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn c33c_c3_persistence_roundtrip_restoration_and_unrelated_config() {
    use crate::keybindings::{ActionId, Context, InputKey, Key, Modifiers};
    let dir = std::env::temp_dir().join(format!("gev-c33c-c3-roundtrip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("state.toml");
    let initial = "preset = \"Matrix\"\ncompact = true\ncomments = false\nai_provider = \"Alpha\"\nfuture_setting = 7\n\n[keybindings]\n\"view.cycle_theme@t\" = \"z\"\n";
    std::fs::write(&path, initial).unwrap();
    // Startup applies valid overrides; the file is not rewritten.
    let mut m = two_root_model();
    m.attach_state(Some(path.clone()), crate::state::load_from_path(&path), false);
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('z'), Modifiers::NONE)),
        Some(ActionId::ViewCycleTheme),
        "stored override applies"
    );
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('t'), Modifiers::NONE)),
        None,
        "replaced default removed"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), initial, "startup never rewrites state");
    // A successful change takes effect immediately and persists only
    // the override table while preserving unrelated configuration.
    c33c_open_grid(&mut m);
    c33c_select_tile(&mut m, "Theme", "code view");
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('k'));
    assert!(!c33b_overlay(&m).capture_active(), "valid assignment accepted");
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('k'), Modifiers::NONE)),
        Some(ActionId::ViewCycleTheme)
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"view.cycle_theme@t\" = \"k\""), "{text}");
    assert!(text.contains("preset = \"Matrix\""), "{text}");
    assert!(text.contains("compact = true"), "{text}");
    assert!(text.contains("comments = false"), "{text}");
    assert!(text.contains("ai_provider = \"Alpha\""), "{text}");
    assert!(text.contains("future_setting = 7"), "{text}");
    press(&mut m, KeyCode::Esc);
    // Restart: a fresh model over the same state file applies it.
    let mut m2 = two_root_model();
    m2.attach_state(Some(path.clone()), crate::state::load_from_path(&path), false);
    assert_eq!(
        m2.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('k'), Modifiers::NONE)),
        Some(ActionId::ViewCycleTheme)
    );
    let before_theme = m2.theme_set.active();
    press(&mut m2, KeyCode::Char('k'));
    assert_ne!(m2.theme_set.active(), before_theme, "rebound key works after restart");
    // Individual restore (r) removes only the selected binding slot.
    c33c_open_grid(&mut m2);
    c33c_select_tile(&mut m2, "Theme", "code view");
    press(&mut m2, KeyCode::Char('r'));
    assert!(!c33b_overlay(&m2).notice_text().unwrap_or("").contains("could not"));
    assert_eq!(
        m2.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('t'), Modifiers::NONE)),
        Some(ActionId::ViewCycleTheme),
        "individual reset restores the default"
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("view.cycle_theme@t"), "override entry removed: {text}");
    assert!(!text.contains("[keybindings]"), "empty keybindings table removed: {text}");
    // The theme cycle made the active preset persist as Default; the
    // reset itself must leave every unrelated field exactly as it was.
    assert!(text.contains("preset = \"Default\""), "{text}");
    assert!(text.contains("compact = true"), "{text}");
    assert!(text.contains("comments = false"), "{text}");
    assert!(text.contains("ai_provider = \"Alpha\""), "{text}");
    assert!(text.contains("future_setting = 7"), "{text}");
    press(&mut m2, KeyCode::Esc);
    // Complete restore (R) clears multiple overrides only.
    let multi = "preset = \"Midnight\"\ncompact = false\n\n[keybindings]\n\"view.cycle_theme@t\" = \"z\"\n\"view.quit@q\" = \"x\"\n";
    std::fs::write(&path, multi).unwrap();
    let mut m3 = two_root_model();
    m3.attach_state(Some(path.clone()), crate::state::load_from_path(&path), false);
    assert_eq!(m3.keybindings.override_count(), 2);
    c33c_open_grid(&mut m3);
    press(&mut m3, KeyCode::Char('R'));
    assert_eq!(m3.keybindings.override_count(), 0, "all defaults restored");
    assert_eq!(
        m3.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('q'), Modifiers::NONE)),
        Some(ActionId::ViewQuit)
    );
    assert_eq!(
        m3.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('t'), Modifiers::NONE)),
        Some(ActionId::ViewCycleTheme)
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("[keybindings]"), "{text}");
    assert!(text.contains("preset = \"Midnight\""), "{text}");
    assert!(text.contains("compact = false"), "{text}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn c33c_c3_failed_writes_leave_effective_binding_and_file_unchanged() {
    use crate::keybindings::{ActionId, Context, InputKey, Key, Modifiers};
    let dir = std::env::temp_dir().join(format!("gev-c33c-c3-fail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("state.toml");
    let initial = "preset = \"Matrix\"\ncompact = true\n";
    std::fs::write(&path, initial).unwrap();
    // A directory at the sidecar lock path makes the transaction fail
    // without touching the existing state file.
    let lock = dir.join("state.toml.lock");
    std::fs::create_dir_all(&lock).unwrap();
    let mut m = two_root_model();
    m.attach_state(Some(path.clone()), crate::state::load_from_path(&path), false);
    c33c_open_grid(&mut m);
    c33c_select_tile(&mut m, "Theme", "code view");
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('k'));
    assert!(!c33b_overlay(&m).capture_active(), "capture ends on write failure");
    let notice = c33b_overlay(&m).notice_text().unwrap_or("").to_string();
    assert!(notice.contains("could not save binding"), "{notice}");
    let flat = c31_e2_squash(&c31_e3_draw(&mut m, 80, 24));
    assert!(flat.contains("could not save binding"), "failure notice visible in grid: {flat}");
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('t'), Modifiers::NONE)),
        Some(ActionId::ViewCycleTheme),
        "previous effective binding unchanged on failure"
    );
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('k'), Modifiers::NONE)),
        None
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), initial, "persisted file unchanged");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn c33c_c3_malformed_conflicting_stored_overrides_are_visible_and_preserved() {
    use crate::keybindings::{ActionId, Context, InputKey, Key, Modifiers};
    let dir = std::env::temp_dir().join(format!("gev-c33c-c3-bad-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("state.toml");
    let initial = "preset = \"Matrix\"\ncompact = true\nfuture = 7\n\n[keybindings]\n\"view.cycle_theme@t\" = \"z\"\n\"view.quit@q\" = \"m\"\n\"view.nope@x\" = \"y\"\n\"view.open_find@/\" = \"bogus\"\n\"editor.save@ctrl+s\" = 3\n";
    std::fs::write(&path, initial).unwrap();
    let mut m = two_root_model();
    m.attach_state(Some(path.clone()), crate::state::load_from_path(&path), false);
    // Valid entry applies; invalid/conflicting entries are skipped.
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('z'), Modifiers::NONE)),
        Some(ActionId::ViewCycleTheme)
    );
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('q'), Modifiers::NONE)),
        Some(ActionId::ViewQuit)
    );
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('m'), Modifiers::NONE)),
        Some(ActionId::ViewToggleComments),
        "conflicting stored override rejected"
    );
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('/'), Modifiers::NONE)),
        Some(ActionId::ViewOpenFind),
        "malformed chord entry ignored"
    );
    let issues = m.keybinding_issues.join("\n");
    assert!(issues.contains("unknown action or binding slot"), "{issues}");
    assert!(issues.contains("unsupported key"), "{issues}");
    assert!(issues.contains("value must be a string"), "{issues}");
    assert!(issues.contains("conflict") || issues.contains("Comments"), "{issues}");
    assert!(
        m.status.as_deref().unwrap_or("").contains("stored override(s) ignored"),
        "startup status summary: {:?}",
        m.status
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), initial, "startup preserves invalid config");
    c33c_open_grid(&mut m);
    let flat = c31_e2_squash(&c31_e3_draw(&mut m, 80, 24));
    assert!(flat.contains("stored keybindings"), "stored issues visible in grid: {flat}");
    // A later valid change preserves the unrelated fields and the raw
    // invalid entries (never silently rewritten).
    c33c_select_tile(&mut m, "Theme", "code view");
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('k'));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"view.cycle_theme@t\" = \"k\""), "{text}");
    assert!(text.contains("\"view.nope@x\""), "{text}");
    assert!(text.contains("\"view.open_find@/\" = \"bogus\""), "{text}");
    assert!(text.contains("\"editor.save@ctrl+s\" = 3"), "{text}");
    assert!(text.contains("preset = \"Matrix\""), "{text}");
    assert!(text.contains("future = 7"), "{text}");
    // Explicit restore-all clears the whole override table and issues.
    press(&mut m, KeyCode::Char('R'));
    assert_eq!(m.keybindings.override_count(), 0);
    assert!(m.keybinding_issues.is_empty());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("[keybindings]"), "{text}");
    assert!(text.contains("preset = \"Matrix\""), "{text}");
    assert!(text.contains("future = 7"), "{text}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn c33c_c3_associated_behavior_and_confirmation_safety_after_rebinding() {
    use crate::keybindings::{parse_chord, ActionId, Context, InputKey, Key, Modifiers};
    // Comments force-offer: rebind m -> v; the refusal notice names v
    // and the two-press force still works with the rebound key.
    let dir = std::env::temp_dir().join(format!("gev-c33c-c3-assoc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("state.toml");
    let mut m = Model::new(loaded_for("sample.py", "# Only section\nx = 1\n"));
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    m.keybindings = m
        .keybindings
        .with_override("view.toggle_comments@m".to_string(), parse_chord("v").unwrap());
    press(&mut m, KeyCode::Char('v'));
    assert_eq!(m.view, ViewKind::Structure);
    assert!(
        m.status.as_deref().unwrap_or("").contains("press v again to show anyway"),
        "force-offer notice uses rebound key: {:?}",
        m.status
    );
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Char('v'));
    assert_eq!(m.view, ViewKind::Structure, "intervening key disarmed force offer");
    press(&mut m, KeyCode::Char('v'));
    assert_eq!(m.view, ViewKind::Comments, "second consecutive v forces comments view");

    // AskPanel test-connection confirmation: rebind Ctrl+T -> Ctrl+K;
    // the disclosure names Ctrl+K and the presentation gate still
    // blocks an unshown confirmation.
    let url = ai_stub(vec![ai_sse(&["unused"])]);
    let mut m = two_root_model();
    m.attach_state(Some(path.clone()), PersistedState::default(), false);
    open_ai_view(&mut m, &url);
    m.ai.open = false;
    m.ai.entries.clear();
    m.keybindings = m.keybindings.with_override(
        "ask.test_connection@ctrl+t".to_string(),
        parse_chord("ctrl+k").unwrap(),
    );
    // Open the panel through /settings/keyboard would need command mode;
    // instead reopen the panel by invoking the same open_ai_view config
    // (the session/fixture stands in for a fresh panel open).
    open_ai_view(&mut m, &url);
    let _ = m.handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
    assert!(
        !ai_notices(&m).iter().any(|n| n.contains("testing stub")),
        "old Ctrl+T no longer arms the test"
    );
    let _ = m.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    assert!(
        ai_notices(&m).iter().any(|n| n.contains("press Ctrl+K again to run it")),
        "disclosure names the rebound key: {:?}",
        ai_notices(&m)
    );
    // Second press before any draw presents the disclosure must remain
    // blocked by the existing presentation authorization.
    let _ = m.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    assert!(
        ai_notices(&m).iter().any(|n| n.contains("cannot test stub yet")),
        "unpresented confirmation blocked: {:?}",
        ai_notices(&m)
    );
    assert_eq!(
        m.keybindings.resolve(Context::AskPanel, &InputKey::new(Key::Char('k'), Modifiers::CONTROL)),
        Some(ActionId::AskTestConnection)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn c33c_c3_individual_restore_targets_the_selected_alias_slot() {
    use crate::keybindings::{ActionId, Context, InputKey, Key, Modifiers};
    let dir = std::env::temp_dir().join(format!("gev-c33c-c3-alias-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("state.toml");
    std::fs::write(
        &path,
        "[keybindings]\n\"view.open_find@/\" = \"alt+j\"\n\"view.open_find@ctrl+f\" = \"alt+p\"\n",
    )
    .unwrap();
    let mut m = two_root_model();
    m.attach_state(Some(path.clone()), crate::state::load_from_path(&path), false);
    assert_eq!(m.keybindings.override_count(), 2);
    c33c_open_grid(&mut m);
    c33c_select_tile(&mut m, "Find", "code view");
    press(&mut m, KeyCode::Tab);
    assert_eq!(c33b_overlay(&m).binding_index(), 1);
    press(&mut m, KeyCode::Char('r'));
    assert_eq!(m.keybindings.override_count(), 1, "only the selected slot reset");
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('j'), Modifiers::ALT)),
        Some(ActionId::ViewOpenFind),
        "sibling override untouched"
    );
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('f'), Modifiers::CONTROL)),
        Some(ActionId::ViewOpenFind),
        "selected slot back to default Ctrl+F"
    );
    assert_eq!(
        m.keybindings.resolve(Context::CodeView, &InputKey::new(Key::Char('p'), Modifiers::ALT)),
        None
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"view.open_find@/\" = \"alt+j\""), "{text}");
    assert!(!text.contains("ctrl+f"), "{text}");
    std::fs::remove_dir_all(&dir).ok();
}

fn c33e_startup_actual(_home: &std::path::Path, repo: &std::path::Path) -> Model {
    let loaded_theme = crate::theme::load();
    let file = repo.join("sample.rs");
    let profiles = rrg::tier2::LazyProfiles::new(None);
    let loaded = match outline::process_file(&file.to_string_lossy(), &profiles) {
        Ok(l) => l,
        Err(_) => panic!("outline"),
    };
    let mut m = Model::with_options(loaded, loaded_theme, false);
    let stored = crate::state::load();
    m.attach_state(crate::state::path(), stored, false);
    m.wait_for_repo_metadata();
    m
}

#[test]
fn c33e_visibility_preferences_survive_actual_startup_and_relaunch() {
    let _g = lock_unpoisoned(&HOME_LOCK);
    let dir = std::env::temp_dir().join(format!("gev-c33e-startup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cfg = dir.join(".config").join("gev");
    std::fs::create_dir_all(&cfg).unwrap();
    // No chrome_bar/repo_bar keys: existing default visibility applies.
    std::fs::write(cfg.join("state.toml"), "preset = \"Default\"\ncompact = false\ncomments = false\n").unwrap();
    let repo_dir = dir.join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::write(repo_dir.join("sample.rs"), "fn a() {\n    x();\n}\n").unwrap();
    l4c1_git(&repo_dir, &["init", "-q"]);
    l4c1_git(&repo_dir, &["config", "user.email", "test@example.com"]);
    l4c1_git(&repo_dir, &["config", "user.name", "Test"]);
    l4c1_commit_all(&repo_dir, "init");
    let _home = EnvRestore::set("HOME", dir.as_os_str());
    let _unset = EnvRestore::remove("GEV_CONFIG_DIR");
    let state_path = cfg.join("state.toml");
    let url = ai_stub(vec![]);

    let startup = |url: &str| {
        let mut m = c33e_startup_actual(&dir, &repo_dir);
        open_ai_view(&mut m, url);
        set_viewport_framed(&mut m, 80, 24, 0);
        m.term_size = (80, 24);
        m.area = Rect::new(0, 0, 80, 24);
        m.rebuild();
        m
    };
    let toggle = |m: &mut Model, cmd: &str| {
        if m.ai.settings.is_some() {
            press(m, KeyCode::Esc);
        }
        c31_run(m, cmd);
        c32_e1_present(m);
        press(m, KeyCode::Right);
        m.status = None;
    };
    let exit_and_flush = |m: &mut Model| {
        if m.ai.settings.is_some() {
            press(m, KeyCode::Esc);
        }
        press(m, KeyCode::Esc);
        let quit = m.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(quit);
        m.flush_state_on_exit();
    };

    // Defaults (neither preference configured): shortcut strip visible.
    let mut m = startup(&url);
    let height_full = m.desired_height();
    let _ = draw_text(&mut m, 80, 24);
    let content_full = m.content_height();
    let before = draw_text(&mut m, 80, 24);
    assert!(c31_e2_squash(&before).contains("←/→ fold"), "default shortcut strip shown");
    assert!(c31_e2_squash(&before).contains("ask ·"), "AI panel chrome shown");
    assert!(before.iter().any(|l| l.contains("Clean")), "default git repository bar shown");

    // Hide chrome, exit via the real quit/flush path, relaunch from state.toml.
    toggle(&mut m, "/settings/ui/chrome");
    assert!(!m.chrome_bar_enabled);
    exit_and_flush(&mut m);
    let saved = std::fs::read_to_string(&state_path).unwrap();
    assert!(saved.contains("chrome_bar = false"), "{saved}");
    let mut m2 = startup(&url);
    assert!(!m2.chrome_bar_enabled, "chrome preference loaded at startup");
    assert_eq!(m2.desired_height(), height_full - 1, "hidden strip row reclaimed");
    let _ = draw_text(&mut m2, 80, 24);
    assert_eq!(m2.content_height(), content_full + 1);
    let after = draw_text(&mut m2, 80, 24);
    let after_flat = c31_e2_squash(&after);
    assert!(!after_flat.contains("←/→ fold"), "relaunched editor hides shortcut strip: {after_flat}");
    assert!(after_flat.contains("ask ·"), "AI panel chrome still shown: {after_flat}");
    assert!(after.iter().any(|l| l.contains("Clean")), "git repository bar remains visible");

    // Hide Git bar too; exit and relaunch with both hidden.
    let mut m3 = startup(&url);
    toggle(&mut m3, "/settings/ui/git");
    assert!(!m3.repo_bar_enabled);
    exit_and_flush(&mut m3);
    let saved = std::fs::read_to_string(&state_path).unwrap();
    assert!(saved.contains("chrome_bar = false"), "{saved}");
    assert!(saved.contains("repo_bar = false"), "{saved}");
    let mut m4 = startup(&url);
    assert!(!m4.chrome_bar_enabled && !m4.repo_bar_enabled, "both hidden after relaunch");
    assert_eq!(m4.desired_height(), height_full - 2);
    let both_hidden = draw_text(&mut m4, 80, 24);
    assert_eq!(m4.content_height(), content_full + 2);
    assert!(!both_hidden.iter().any(|l| l.contains("Clean")), "git bar hidden");
    assert!(!c31_e2_squash(&both_hidden).contains("←/→ fold"), "shortcut strip hidden");
    // An unrelated preference write preserves both visibility settings.
    m4.toggle_compact();
    let saved = std::fs::read_to_string(&state_path).unwrap();
    assert!(saved.contains("chrome_bar = false"), "{saved}");
    assert!(saved.contains("repo_bar = false"), "{saved}");
    exit_and_flush(&mut m4);

    // Restore both through settings, exit and relaunch: both visible again.
    let mut m5 = startup(&url);
    toggle(&mut m5, "/settings/ui/chrome");
    toggle(&mut m5, "/settings/ui/git");
    assert!(m5.chrome_bar_enabled && m5.repo_bar_enabled);
    exit_and_flush(&mut m5);
    let stored = crate::state::load_from_path(&state_path);
    assert_eq!(stored.chrome_bar, Some(true));
    assert_eq!(stored.repo_bar, Some(true));
    let mut m6 = startup(&url);
    assert!(m6.chrome_bar_enabled && m6.repo_bar_enabled, "both restored after relaunch");
    let restored = draw_text(&mut m6, 80, 24);
    assert!(c31_e2_squash(&restored).contains("←/→ fold"), "restored shortcut strip drawn");
    assert!(restored.iter().any(|l| l.contains("Clean")), "restored git bar drawn");
    let _ = std::fs::remove_dir_all(&dir);
}

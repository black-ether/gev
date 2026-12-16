use super::super::render::draw;
use super::*;
use crate::ai;
use crate::model::RowKind;
use crate::outline::finish;
use rrg::model::{Section, Stats, Tier};

// ------------------------------------------------
// Rendered-text selection (view mode + AI panel;
// see `crate::textsel`).
// ------------------------------------------------

fn scroll_down(m: &mut Model, col: u16, row: u16) {
    m.handle_mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: col,
        row,
        modifiers: KeyModifiers::NONE,
    });
}

#[test]
fn view_click_toggles_on_release_and_a_drag_selects_instead() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    let expanded = m.expanded.clone();
    // Rows: 0 file header, 1 `fn a` header, 2 the
    // blank gap line, 3 `fn b` header (both sections
    // start collapsed in this synthetic model).
    // A press alone no longer toggles: the click
    // completes on release, so a drag can supersede
    // it. The row selection still lands on the press.
    mouse_down(&mut m, 4, 3);
    assert_eq!(m.expanded, expanded, "no toggle on press");
    assert_eq!(m.selected, 3, "the press selects the row");
    mouse_up(&mut m, 4, 3);
    assert_ne!(m.expanded, expanded, "the click toggles");
    assert!(m.selection.is_none(), "a plain click selects no text");
    // A drag across the first header selects rendered
    // text and toggles nothing.
    let expanded0 = m.expanded.clone();
    mouse_down(&mut m, 0, 1);
    mouse_drag(&mut m, 16, 1);
    mouse_up(&mut m, 16, 1);
    assert_eq!(m.expanded, expanded0, "a drag never toggles");
    let sel = m.selection.expect("the drag left a selection");
    assert_eq!(sel.region, crate::textsel::SelRegion::Outline);
    let _ = draw_text(&mut m, 80, 24);
    assert!(
        m.selection_text.contains("fn a"),
        "the copy text is the rendered row: {:?}",
        m.selection_text
    );
}

#[test]
fn view_ctrl_c_copies_only_with_a_selection() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    // No selection: Ctrl+C stays the established
    // no-op — nothing reaches the clipboard path.
    press_ctrl(&mut m, KeyCode::Char('c'));
    assert!(m.take_clipboard_osc52().is_none());
    assert!(m.status.is_none());
    // With a selection it copies and says so.
    mouse_down(&mut m, 0, 1);
    mouse_drag(&mut m, 8, 1);
    mouse_up(&mut m, 8, 1);
    let _ = draw_text(&mut m, 80, 24);
    press_ctrl(&mut m, KeyCode::Char('c'));
    let status = m.status.clone().unwrap_or_default();
    assert!(status.starts_with("copied "), "status: {status}");
    assert!(status.ends_with(" chars"), "status: {status}");
    assert!(
        m.take_clipboard_osc52().is_some(),
        "the OSC 52 payload was queued"
    );
}

#[test]
fn selection_clears_on_esc_scroll_and_other_keys() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    let drag = |m: &mut Model| {
        mouse_down(m, 0, 1);
        mouse_drag(m, 8, 1);
        mouse_up(m, 8, 1);
        assert!(m.selection.is_some());
    };
    // Esc clears the selection instead of quitting.
    drag(&mut m);
    let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!quit, "Esc with a selection does not quit");
    assert!(m.selection.is_none());
    // A scroll clears it too.
    drag(&mut m);
    scroll_down(&mut m, 4, 4);
    assert!(m.selection.is_none(), "scrolling clears the selection");
    // Any other key clears it as a side effect.
    drag(&mut m);
    press(&mut m, KeyCode::Down);
    assert!(m.selection.is_none(), "acting clears the selection");
}

#[test]
fn panel_drag_selects_transcript_text_and_ctrl_c_copies() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    open_ai(&mut m, "http://127.0.0.1:9");
    let _ = draw_text(&mut m, 80, 24);
    let outer = m.ai.outer_rect.expect("the panel was drawn");
    // Drag across the send-preview row: it sits
    // directly under the transcript area.
    let inner = m.ai.rect.expect("the panel inner rect");
    let row = inner.y + m.ai.last_visible as u16;
    assert!(row > outer.y && row < outer.y + outer.height);
    mouse_down(&mut m, outer.x + 1, row);
    mouse_drag(&mut m, outer.x + 12, row);
    mouse_up(&mut m, outer.x + 12, row);
    let sel = m.selection.expect("the panel drag selected");
    assert_eq!(sel.region, crate::textsel::SelRegion::Panel);
    let _ = draw_text(&mut m, 80, 24);
    assert!(
        !m.selection_text.trim().is_empty(),
        "the transcript text was captured: {:?}",
        m.selection_text
    );
    press_ctrl(&mut m, KeyCode::Char('c'));
    assert!(m.take_clipboard_osc52().is_some(), "the copy was queued");
    // Esc clears the selection, not the panel.
    mouse_down(&mut m, outer.x + 1, row);
    mouse_drag(&mut m, outer.x + 12, row);
    mouse_up(&mut m, outer.x + 12, row);
    assert!(m.selection.is_some());
    press(&mut m, KeyCode::Esc);
    assert!(m.selection.is_none());
    assert!(m.ai.open, "the panel stayed open");
}

// ------------------------------------------------
// Ask-on-selection: the outline text selection as
// the AI target (see `selection_target`).
// ------------------------------------------------

fn mouse_right(m: &mut Model, column: u16, row: u16) {
    mouse(m, MouseEventKind::Down(MouseButton::Right), column, row);
}

#[test]
fn selection_target_expands_a_folded_header_to_the_whole_section() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    // Rows: 0 file header, 1 `fn a` header (folded),
    // 2 the line-4 root row, 3 `fn b` header.
    drag_rows(&mut m, 1, 1);
    let (target, path) = m.selection_target().expect("a selection target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (1, 3));
    assert_eq!(
        target.blocks,
        vec![ai::TargetBlock {
            start_line: 1,
            end_line: 3,
            source: "fn a() {\n    x();\n}".to_string(),
        }]
    );
    // The selection IS section a: a contains it and
    // takes the outline marker.
    assert_eq!(path, Some(vec![0]));
    assert_eq!(target.container.as_deref(), Some("fn a() {"));
}

#[test]
fn selection_target_body_rows_are_their_lines_with_the_section_as_container() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    // Rows now: 0 header, 1 a header, 2 body line 2,
    // 3 body line 3, 4 root line 4, 5 b header.
    drag_rows(&mut m, 2, 3);
    let (target, path) = m.selection_target().expect("a selection target");
    assert_eq!(target.blocks.len(), 1);
    assert_eq!(
        (target.blocks[0].start_line, target.blocks[0].end_line),
        (2, 3)
    );
    assert_eq!(target.blocks[0].source, "    x();\n}");
    assert_eq!(path, Some(vec![0]));
    assert_eq!(target.container.as_deref(), Some("fn a() {"));
    // The context message names the selection and
    // its container, marks a's header in the
    // outline, and fences exactly lines 2–3.
    m.ai.session.set_config(ai_test_config("http://127.0.0.1:9"));
    m.ai.target = Some(target);
    m.ai.target_path = path;
    let messages = m.ai_pending_messages("What does this do?");
    let content = &messages[1].content;
    assert!(
        content.contains("Target: selection, lines 2-3 (in fn a() {)"),
        "{content}"
    );
    assert!(content.contains(">>> "), "the outline marks a: {content}");
    assert!(content.contains("```rust\n    x();\n}\n```"), "{content}");
    assert!(
        !content.contains("y();"),
        "nothing outside the selection: {content}"
    );
}

#[test]
fn selection_target_merges_a_body_line_and_the_gap_line_after_it() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    // Body line 3 (row 3) and the root gap line 4
    // (row 4) are adjacent in the source: one block,
    // and no single section contains the span.
    drag_rows(&mut m, 3, 4);
    let (target, path) = m.selection_target().expect("a selection target");
    assert_eq!(target.blocks.len(), 1, "adjacent lines merge");
    assert_eq!((target.start_line, target.end_line), (3, 4));
    assert_eq!(target.blocks[0].source, "}\n");
    assert_eq!(path, None);
    assert_eq!(target.container, None);
}

#[test]
fn selection_target_keeps_disjoint_ranges_as_labeled_blocks() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.expanded.insert(vec![1]);
    press(&mut m, KeyCode::Char('c')); // compact: the line-4 gap row vanishes
    // Rows now: 0 header, 1 a header, 2 body 2,
    // 3 body 3, 4 b header, 5 body 6, 6 body 7.
    drag_rows(&mut m, 3, 5);
    let (target, _) = m.selection_target().expect("a selection target");
    assert_eq!(
        target.blocks.len(),
        2,
        "the hidden gap splits the ranges: {:?}",
        target.blocks
    );
    assert_eq!(
        (target.blocks[0].start_line, target.blocks[0].end_line),
        (3, 3)
    );
    assert_eq!(
        (target.blocks[1].start_line, target.blocks[1].end_line),
        (5, 6)
    );
    assert_eq!(target.total_lines(), 3);
    // The context message labels each block.
    let msg = ai::context_message("two.rs", "rust", "", &target, "Why?");
    assert!(msg.contains("Lines 3–3:\n```rust\n}\n```"), "{msg}");
    assert!(
        msg.contains("Lines 5–6:\n```rust\nfn b() {\n    y();\n```"),
        "{msg}"
    );
}

#[test]
fn ai_config_path_resolves_under_home_config_dir() {
    // A2 characterization: the default ai.toml
    // location is `<home>/.config/gev/ai.toml` —
    // beside theme.toml and state.toml.
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("path");
    assert_eq!(ai::ai_path(), Some(home.ai_toml_path()));
}

#[test]
fn ai_config_missing_file_loads_the_built_in_defaults() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let _home = ConfigHome::new("missing");
    assert_eq!(ai::load_providers(), ai::AiProviders::default());
    assert_eq!(ai::load_config(), ai::AiConfig::default());
}

#[test]
fn ai_config_file_loads_with_selector_and_per_field_fallback() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("file");
    home.write_ai_toml(
        "provider = \"Second\"\n\
         [[providers]]\nname = \"First\"\nbase_url = \"https://one.example/v1\"\nmodel = \"m1\"\napi_key_env = \"K1\"\n\
         [[providers]]\nname = \"Second\"\nbase_url = \"https://two.example/v1\"\n",
    );
    let providers = ai::load_providers();
    assert_eq!(providers.list.len(), 2);
    assert_eq!(providers.preferred.as_deref(), Some("Second"));
    // The effective config follows the file's
    // selector; fields the chosen entry omits stay
    // as the entry leaves them (model unchosen, key
    // env keyless) — no defaults are invented here.
    let cfg = ai::load_config();
    assert_eq!(cfg.provider_name, "Second");
    assert_eq!(cfg.base_url, "https://two.example/v1");
    assert_eq!(cfg.model, "", "an absent model stays unchosen");
    assert_eq!(cfg.api_key_env, "", "an absent key env is keyless");
    // Flat fields fill per field: only the model is
    // overridden, the rest fall back to the defaults.
    home.write_ai_toml("model = \"only/model\"\n");
    let cfg = ai::load_config();
    assert_eq!(cfg.model, "only/model");
    assert_eq!(cfg.base_url, ai::AiConfig::default().base_url);
    assert_eq!(cfg.api_key_env, ai::AiConfig::default().api_key_env);
}

#[test]
fn ai_config_malformed_or_unreadable_file_loads_the_defaults() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("bad");
    home.write_ai_toml("this is = = not toml");
    assert_eq!(ai::load_providers(), ai::AiProviders::default());
    assert_eq!(ai::load_config(), ai::AiConfig::default());
    // A directory where the file belongs cannot be
    // read as text: defaults again, never a panic.
    let _ = std::fs::remove_file(home.ai_toml_path());
    std::fs::create_dir_all(home.ai_toml_path()).unwrap();
    assert_eq!(ai::load_providers(), ai::AiProviders::default());
    assert_eq!(ai::load_config(), ai::AiConfig::default());
}

#[test]
fn ai_template_is_created_once_and_never_overwritten() {
    let _guard = lock_unpoisoned(&HOME_LOCK);
    let home = ConfigHome::new("template");
    let path = home.ai_toml_path();
    assert!(!path.exists());
    assert_eq!(ai::ensure_template(), Some(path.clone()));
    let written = std::fs::read_to_string(&path).unwrap();
    assert_eq!(written, ai::AI_TEMPLATE);
    // The created template loads as the defaults.
    assert_eq!(ai::load_providers(), ai::AiProviders::default());
    // An existing file — template or hand-edited —
    // is never overwritten.
    std::fs::write(&path, "model = \"mine\"\n").unwrap();
    assert_eq!(ai::ensure_template(), Some(path.clone()));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "model = \"mine\"\n"
    );
}

#[test]
fn a_with_a_selection_asks_about_it_and_the_snapshot_survives_clearing() {
    let url = ai_stub(vec![ai_sse(&["Selection answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    drag_rows(&mut m, 2, 3);
    // `a` is the one key that does not clear the
    // selection first: the panel opens with the
    // selection attached, and the highlight stays.
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    assert!(m.selection.is_some(), "the marker highlight survives");
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (2, 3));
    let preview = m.ai_preview();
    assert!(
        preview.starts_with("selection · lines 2–3 · 2 lines · "),
        "{preview}"
    );
    assert!(!preview.contains("stub/model") && !preview.contains(" @ "), "{preview}");
    assert!(preview.contains("tokens"), "functional preview info preserved: {preview}");
    // Clearing the selection now must not touch the
    // snapshotted target.
    m.clear_selection();
    let target = m.ai.target.as_ref().expect("still a target");
    assert_eq!((target.start_line, target.end_line), (2, 3));
    // The ask goes out with the selection as the
    // context, under the selection's default
    // question.
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let first = &m.ai.session.history()[0].content;
    assert!(
        first.contains("Target: selection, lines 2-3 (in fn a() {)"),
        "{first}"
    );
    assert!(first.contains("    x();"), "{first}");
    assert!(
        first.contains("Question: Explain these lines."),
        "{first}"
    );
    assert_eq!(ai_answers(&m), vec!["Selection answer."]);
}

#[test]
fn right_click_inside_a_selection_asks_outside_does_nothing() {
    let url = ai_stub(vec![]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    drag_rows(&mut m, 1, 1);
    // A right-click outside the selection: nothing.
    mouse_right(&mut m, 20, 3);
    assert!(!m.ai.open);
    // Inside the selection: the panel opens with
    // the folded section's full range attached.
    mouse_right(&mut m, 5, 1);
    assert!(m.ai.open);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (1, 3));
    // With the panel open, right-clicks are inert.
    mouse_right(&mut m, 5, 1);
    assert!(m.ai.open);
    // And with no selection at all, nothing opens.
    let mut m2 = two_root_model();
    set_viewport(&mut m2, 80, 24, 0);
    mouse_right(&mut m2, 5, 1);
    assert!(!m2.ai.open);
}

#[test]
fn comments_view_selection_asks_about_the_comment_section() {
    let mut m = Model::new(loaded_for("c.py", COMMENT_RICH_PY));
    set_viewport(&mut m, 80, 24, 0);
    press(&mut m, KeyCode::Char('m'));
    // Comments rows: 0 file header, 1 the line-1
    // root row, 2 Alpha's header, 3 Beta, 4 Gamma.
    drag_rows(&mut m, 2, 2);
    let (target, path) = m.selection_target().expect("a selection target");
    assert!(target.selection);
    assert_eq!(path, Some(vec![0]));
    assert_eq!(target.container.as_deref(), Some("Alpha section"));
    // Alpha's header row expands to its whole
    // candidate range: the comment and the code
    // line under it.
    assert_eq!((target.start_line, target.end_line), (2, 3));
    assert_eq!(target.blocks[0].source, "# Alpha section\nx = 1");
}

/// `draw_text`'s draw, returning the frame buffer
/// itself (for style assertions).
fn draw_buffer(m: &mut Model, w: u16, h: u16) -> ratatui::buffer::Buffer {
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("test terminal");
    terminal.draw(|f| draw(f, m)).expect("draw succeeds");
    terminal.backend().buffer().clone()
}

#[test]
fn view_cursor_moves_without_selecting_and_fold_keys_follow_it() {
    use ratatui::{backend::{Backend, TestBackend}, style::Modifier, Terminal};

    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    for row in [1, 2, 3, 2] {
        match row {
            3 => click_at(&mut m, 8, row),
            2 if m.selected == 1 => press(&mut m, KeyCode::Down),
            2 => press(&mut m, KeyCode::Up),
            _ => {}
        }
        terminal.draw(|frame| draw(frame, &mut m)).unwrap();
        assert_eq!(terminal.backend_mut().get_cursor_position().unwrap().y, row);
        assert!(m.view_selection.is_none());
        assert!(!terminal.backend().buffer()[(8, row)].modifier.contains(Modifier::REVERSED));
    }
    press(&mut m, KeyCode::Up);
    press(&mut m, KeyCode::Right);
    assert!(m.expanded.contains(&vec![0]));
    press(&mut m, KeyCode::Left);
    assert!(m.expanded.is_empty());
}

#[test]
fn view_selection_extends_in_both_directions_and_shift_click_keeps_its_anchor() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    press_shift(&mut m, KeyCode::Down);
    assert_eq!(m.view_selection_range(), Some((1, 7)));
    press_shift(&mut m, KeyCode::Up);
    assert_eq!(m.view_selection_range(), Some((1, 3)));
    for kind in [MouseEventKind::Down(MouseButton::Left), MouseEventKind::Up(MouseButton::Left)] {
        m.handle_mouse(MouseEvent { kind, column: 8, row: 3, modifiers: KeyModifiers::SHIFT });
    }
    assert_eq!(m.view_selection_range(), Some((1, 7)));
    assert!(!m.ai.open);
    press(&mut m, KeyCode::Up);
    assert!(m.view_selection.is_none());
}

#[test]
fn view_delete_stages_a_folded_section_and_preserves_unselected_bytes() {
    let source = "\u{feff}fn a() {\r\n    x();\r\n}\r\n\nfn b() {\r\n    y();\n}";
    let (mut m, path) = temp_model("viewdelete", source);
    set_viewport(&mut m, 80, 24, 0);
    press(&mut m, KeyCode::Delete);
    assert!(m.edit.is_none(), "focus alone cannot delete a section");
    click_at(&mut m, 8, 1);
    click_at(&mut m, 8, 1);
    press(&mut m, KeyCode::Delete);
    assert_eq!(std::fs::read(&path).unwrap(), source.as_bytes());
    assert!(m.edit.as_ref().unwrap().dirty);
    press_ctrl(&mut m, KeyCode::Char('z'));
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "fn a() {");
    press_ctrl(&mut m, KeyCode::Char('y'));
    press_ctrl_s(&mut m);
    assert!(m.edit.is_none());
    assert_eq!(std::fs::read(&path).unwrap(), b"\xef\xbb\xbf\nfn b() {\r\n    y();\n}");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn view_select_all_and_backspace_include_folded_lines_and_keep_the_save_guard() {
    let (mut m, path) = temp_model("viewdeleteall", TWO_ROOT_SRC);
    set_viewport(&mut m, 80, 2, 0);
    press_ctrl(&mut m, KeyCode::Char('a'));
    assert!(!m.ai.open);
    assert_eq!(m.view_selection_range(), Some((1, 7)));
    press(&mut m, KeyCode::Backspace);
    let edit = m.edit.as_ref().unwrap();
    assert_eq!(edit.lines.len(), 1);
    assert!(edit.lines[0].text.is_empty());
    std::fs::write(&path, b"changed elsewhere").unwrap();
    press_ctrl_s(&mut m);
    assert_eq!(m.edit.as_ref().unwrap().pending, Some(crate::edit::Pending::Reload));
    assert_eq!(std::fs::read(&path).unwrap(), b"changed elsewhere");
    std::fs::write(&path, TWO_ROOT_SRC).unwrap();
    press(&mut m, KeyCode::Char('n'));
    press_ctrl_s(&mut m);
    assert!(m.edit.is_none());
    assert_eq!(std::fs::read(&path).unwrap(), b"");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn panel_target_follows_a_new_selection_made_while_open() {
    let url = ai_stub(vec![ai_sse(&["New selection answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    // Rows: 0 header, 1 a header, 2 body 2, 3 body 3,
    // 4 root 4, 5 b header. Ask about lines 2–3.
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (2, 3));
    // With the panel OPEN, drag a different
    // selection — fn b's folded header, lines 5–7.
    // The target follows it: in the preview, and in
    // what the next send carries.
    drag_rows(&mut m, 5, 5);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (5, 7));
    let preview = m.ai_preview();
    assert!(
        preview.starts_with("selection · lines 5–7 · 3 lines · "),
        "{preview}"
    );
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let first = &m.ai.session.history()[0].content;
    assert!(
        first.contains("Target: selection, lines 5-7 (in fn b() {)"),
        "{first}"
    );
    assert!(!first.contains("lines 2-3"), "{first}");
    assert_eq!(ai_answers(&m), vec!["New selection answer."]);
}

#[test]
fn panel_target_falls_back_when_an_outline_click_clears_the_selection() {
    let url = ai_stub(vec![]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.target.as_ref().expect("a target").selection);
    // A plain click on the line-4 root row: the
    // press clears the selection and no drag
    // follows, so the target falls back to the
    // cursor's target — the gap block at line 4.
    click_at(&mut m, 4, 4);
    assert!(m.selection.is_none());
    let target = m.ai.target.as_ref().expect("a target");
    assert!(!target.selection);
    assert!(target.gap);
    assert_eq!((target.start_line, target.end_line), (4, 4));
    let preview = m.ai_preview();
    assert!(!preview.starts_with("selection ·"), "{preview}");
}

#[test]
fn panel_target_stays_with_the_conversation_after_the_first_send() {
    let url = ai_stub(vec![ai_sse(&["First answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(m.ai.session.history().len(), 2);
    // A new selection now belongs to the NEXT
    // conversation, not this one: the target stays
    // with what was sent, and the preview is the
    // follow-up line.
    drag_rows(&mut m, 5, 5);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (2, 3));
    let preview = m.ai_preview();
    assert!(preview.starts_with("follow-up · "), "{preview}");
}

#[test]
fn panel_target_never_retargets_an_in_flight_send() {
    let url = ai_stub_drip(vec![], &[sse_content("par"), sse_content("tial")]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    press(&mut m, KeyCode::Enter);
    ai_wait_until(&mut m, "the drip to start", |m| {
        ai_answers(m).iter().any(|a| a.contains("par"))
    });
    assert!(m.ai.streaming(), "the send is in flight");
    // Dragging a new selection mid-flight must not
    // touch the dispatched turn's target.
    drag_rows(&mut m, 5, 5);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (2, 3));
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.streaming(), "Esc cancelled the request");
}

#[test]
fn title_double_click_selects_the_section_and_the_gutter_still_toggles() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    // Rows: 0 file header, 1 `fn a` header (folded),
    // 2 the line-4 root row, 3 `fn b` header. The
    // header text is `1 ▶ | fn a() {`: the gutter
    // (number, marker, `|`) spans columns 0–4 and
    // the title text begins at column 6.
    // A click on the title text selects the
    // section: no toggle, no text selection — and
    // the target is the section's full range, the
    // same target a drag over the folded header
    // gives (see
    // selection_target_expands_a_folded_header…).
    click_at(&mut m, 8, 1);
    click_at(&mut m, 8, 1);
    assert!(m.expanded.is_empty(), "a title click does not toggle");
    assert!(m.selection.is_none(), "and creates no text selection");
    assert!(m.view_selection.is_some());
    let (target, path) = m.selection_target().expect("a selection target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (1, 3));
    assert_eq!(
        target.blocks,
        vec![ai::TargetBlock {
            start_line: 1,
            end_line: 3,
            source: "fn a() {\n    x();\n}".to_string(),
        }]
    );
    assert_eq!(path, Some(vec![0]));
    assert_eq!(target.container.as_deref(), Some("fn a() {"));
    // The draw paints the section's span and the
    // copy text is its rendered text.
    let _ = draw_text(&mut m, 80, 24);
    assert!(
        m.selection_text.contains("fn a() {"),
        "copy text: {:?}",
        m.selection_text
    );
    // Esc clears the section selection like any
    // other (and does not quit).
    let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!quit, "Esc with a selection does not quit");
    assert!(m.view_selection.is_none());
    // A click on the gutter — the fold marker's
    // zone — keeps the click's original action.
    click_at(&mut m, 2, 3);
    assert!(m.expanded.contains(&vec![1]), "the gutter click toggles");
    assert!(
        m.view_selection.is_none(),
        "a gutter click selects nothing"
    );
}

#[test]
fn title_double_click_on_an_expanded_section_paints_its_whole_span() {
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    // Rows: 0 header, 1 a header, 2 body 2, 3 body
    // 3, 4 root 4, 5 b header. Click a's title text:
    // the target is still the section's full range,
    // and the paint covers the header AND its body
    // rows — the body rows are not the cursor row,
    // so their REVERSED cells are the selection
    // paint, not the cursor's.
    click_at(&mut m, 8, 1);
    click_at(&mut m, 8, 1);
    assert!(m.view_selection.is_some());
    let (target, _) = m.selection_target().expect("a selection target");
    assert_eq!((target.start_line, target.end_line), (1, 3));
    use ratatui::style::Modifier;
    let buf = draw_buffer(&mut m, 80, 24);
    for row in [2u16, 3] {
        assert!(
            buf[(0, row)].modifier.contains(Modifier::REVERSED),
            "body row {row} is painted selected"
        );
    }
    for row in [4u16, 5] {
        assert!(
            !buf[(0, row)].modifier.contains(Modifier::REVERSED),
            "row {row} outside the section is not painted"
        );
    }
}

#[test]
fn title_double_click_then_a_opens_the_panel_on_the_whole_section() {
    let url = ai_stub(vec![]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    // Rows: 0 header, 1 a header, 2 root 4, 3 b
    // header. Click b's title text, then ask: the
    // panel opens on the whole section, through
    // the same `a` path a drag selection takes.
    click_at(&mut m, 8, 3);
    click_at(&mut m, 8, 3);
    assert!(m.view_selection.is_some());
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (5, 7));
    let preview = m.ai_preview();
    assert!(
        preview.starts_with("selection · lines 5–7 · 3 lines · "),
        "{preview}"
    );
}

#[test]
fn title_double_click_retargets_an_open_panel_and_the_send_follows() {
    let url = ai_stub(vec![ai_sse(&["Section answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    // Open the panel with no selection: the target
    // is the cursor's section (fn a, lines 1–3).
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(!target.selection);
    assert_eq!((target.start_line, target.end_line), (1, 3));
    // Click fn b's title text: the panel retargets
    // to the whole section — preview and send.
    click_at(&mut m, 8, 3);
    click_at(&mut m, 8, 3);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (5, 7));
    let preview = m.ai_preview();
    assert!(
        preview.starts_with("selection · lines 5–7 · 3 lines · "),
        "{preview}"
    );
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let first = &m.ai.session.history()[0].content;
    assert!(
        first.contains("Target: selection, lines 5-7 (in fn b() {)"),
        "{first}"
    );
    assert_eq!(ai_answers(&m), vec!["Section answer."]);
}

// ------------------------------------------------
// Reopening the panel against an existing
// conversation: a selection trigger restarts the
// conversation unless the selection is the very
// one the conversation was started with.
// ------------------------------------------------

#[test]
fn selection_reopen_with_a_different_selection_starts_fresh() {
    let url = ai_stub(vec![
        ai_sse(&["First answer."]),
        ai_sse(&["Second answer."]),
    ]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    // Rows: 0 header, 1 a header, 2 body 2, 3 body 3,
    // 4 root 4, 5 b header. Ask about lines 2–3.
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["First answer."]);
    assert_eq!(m.ai.session.history().len(), 2);
    // Close, select a different range (fn b's
    // folded header: lines 5–7), and reopen with
    // `a`: the old conversation must NOT come back.
    press(&mut m, KeyCode::Esc);
    assert!(!m.ai.open);
    drag_rows(&mut m, 5, 5);
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (5, 7));
    assert!(m.ai.session.history().is_empty(), "the old history is gone");
    assert!(ai_answers(&m).is_empty(), "the old transcript is gone");
    let preview = m.ai_preview();
    assert!(
        preview.starts_with("selection · lines 5–7 · 3 lines · "),
        "{preview}"
    );
    // The fresh conversation's first send carries
    // the new selection, not the old one's context.
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(m.ai.session.history().len(), 2);
    let first = &m.ai.session.history()[0].content;
    assert!(
        first.contains("Target: selection, lines 5-7 (in fn b() {)"),
        "{first}"
    );
    assert!(!first.contains("lines 2-3"), "{first}");
    assert_eq!(ai_answers(&m), vec!["Second answer."]);
}

#[test]
fn selection_reopen_with_the_same_selection_restores_the_conversation() {
    let url = ai_stub(vec![ai_sse(&["First answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(m.ai.session.history().len(), 2);
    // Close and re-select the SAME lines (a fresh
    // drag over the same rows): the ranges match
    // the stored target's, so the conversation
    // reopens unchanged.
    press(&mut m, KeyCode::Esc);
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    assert_eq!(m.ai.session.history().len(), 2, "the history is kept");
    assert_eq!(ai_answers(&m), vec!["First answer."]);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (2, 3));
}

#[test]
fn plain_reopen_without_a_selection_restores_the_conversation() {
    let url = ai_stub(vec![ai_sse(&["First answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(m.ai.session.history().len(), 2);
    // Close, clear the selection entirely, and
    // reopen with a plain `a`: no comparison is
    // made — the conversation (and its selection
    // target) comes back exactly as it was.
    press(&mut m, KeyCode::Esc);
    m.clear_selection();
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    assert_eq!(m.ai.session.history().len(), 2, "the history is kept");
    assert_eq!(ai_answers(&m), vec!["First answer."]);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (2, 3));
}

#[test]
fn selection_reopen_against_a_section_conversation_starts_fresh() {
    let url = ai_stub(vec![
        ai_sse(&["Section answer."]),
        ai_sse(&["Selection answer."]),
    ]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::new(&url);
    let mut m = two_root_model();
    set_viewport(&mut m, 80, 24, 0);
    // No selection: plain `a` starts a conversation
    // on the cursor's section (fn a, lines 1–3).
    press(&mut m, KeyCode::Char('a'));
    let target = m.ai.target.as_ref().expect("a target");
    assert!(!target.selection, "a section target");
    assert_eq!((target.start_line, target.end_line), (1, 3));
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["Section answer."]);
    assert_eq!(m.ai.session.history().len(), 2);
    // Close and select fn a's folded header — the
    // SAME lines 1–3 as the section target. A
    // section target never matches a selection, so
    // even this restarts the conversation.
    press(&mut m, KeyCode::Esc);
    drag_rows(&mut m, 1, 1);
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    assert!(m.ai.session.history().is_empty(), "the old history is gone");
    assert!(ai_answers(&m).is_empty(), "the old transcript is gone");
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection, "the new target is the selection");
    assert_eq!((target.start_line, target.end_line), (1, 3));
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(m.ai.session.history().len(), 2);
    let first = &m.ai.session.history()[0].content;
    assert!(
        first.contains("Target: selection, lines 1-3"),
        "{first}"
    );
    assert_eq!(ai_answers(&m), vec!["Selection answer."]);
}

// ------------------------------------------------
// The folded context policy: the first message is
// the current folded view, the cursor target a
// reference only, and a selection's lines attached
// only where the view does not already show them.
// ------------------------------------------------

/// Two sections with distinctive body lines (the
/// `two_root_model` shape): alpha at 1–3, a blank
/// root line 4, beta at 5–7.
fn folded_model() -> Model {
    let src = "fn alpha() {\n    alpha_body();\n}\n\nfn beta() {\n    beta_body();\n}\n";
    let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
    let sections = vec![
        Section::new("fn", "fn alpha() {", 1, 3),
        Section::new("fn", "fn beta() {", 5, 7),
    ];
    let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
    let outline = FileOutline {
        path: "fold.rs".to_string(),
        lang: "rust".to_string(),
        total_lines: lines.len(),
        tier: Tier::Generic,
        hash: String::new(),
        sections,
        stats,
        fallback_reason: None,
        lang_unknown: false,
    };
    Model::new(finish(outline, lines))
}

/// The row index of the section header at `path`.
fn header_row(m: &Model, path: &[usize]) -> usize {
    m.rows
        .iter()
        .position(|r| matches!(&r.kind, RowKind::Section { head, .. } if head == path))
        .expect("the section has a header row")
}

#[test]
fn folded_collapsed_sections_send_headers_only() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["Folded answer."])]);
    let mut m = folded_model();
    m.selected = header_row(&m, &[0]);
    open_ai_folded(&mut m, &url);
    // The preview names the policy, the view's row
    // count, and the reference-only target.
    let preview = m.ai_preview();
    assert!(
        preview.starts_with(
            "folded view · 4 rows · target: section fn alpha() { (reference only) · "
        ),
        "{preview}"
    );
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["Folded answer.".to_string()]);
    let first = &m.ai.session.history()[0].content;
    // The view text: the header row and both
    // sections' header lines — and no hidden body
    // lines anywhere.
    assert!(
        first.starts_with("File: fold.rs (rust)\n\nView:\nfold.rs\n"),
        "{first}"
    );
    // The whole view block, byte for byte: header
    // row, both section lines at outline depth, the
    // numbered blank root line.
    assert!(
        first.contains(
            "View:\nfold.rs\n    1-3  fn alpha() {\n    4  \n    5-7  fn beta() {\n\nTarget:"
        ),
        "{first}"
    );
    assert!(!first.contains("alpha_body"), "collapsed body stays out: {first}");
    assert!(!first.contains("beta_body"), "collapsed body stays out: {first}");
    // No separate outline block, no attached source.
    assert!(!first.contains("Outline:"), "{first}");
    assert!(!first.contains("```"), "{first}");
    // The cursor target is a reference: name +
    // range, source explicitly not attached.
    assert!(
        first.contains(
            "Target: fold.rs › fn alpha() { (lines 1-3) — reference only: its source is not attached"
        ),
        "{first}"
    );
    assert!(!first.contains("It is visible in the view above"), "{first}");
    // The wire body carries the same first message,
    // under the folded system prompt.
    let bodies = lock_unpoisoned(&bodies);
    assert_eq!(bodies.len(), 1, "one request went out");
    let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(body["messages"][1]["content"], first.as_str());
    let system = body["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("current folded view of the file"), "{system}");
    assert!(
        system.contains("Collapsed sections appear as header lines only"),
        "{system}"
    );
}

#[test]
fn folded_expanded_section_shows_its_lines_in_the_view() {
    let url = ai_stub(vec![ai_sse(&["Expanded answer."])]);
    let mut m = folded_model();
    m.expanded.insert(vec![0]);
    m.rebuild();
    m.selected = header_row(&m, &[0]);
    open_ai_folded(&mut m, &url);
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let first = &m.ai.session.history()[0].content;
    // Alpha's body lines ride along as numbered
    // view rows; beta stays collapsed and hidden.
    assert!(first.contains("    2        alpha_body();"), "{first}");
    assert!(first.contains("    3    }"), "{first}");
    assert!(!first.contains("beta_body"), "{first}");
    assert!(!first.contains("```"), "nothing is attached: {first}");
    // The target note says the section is visible
    // in the view above.
    assert!(
        first.contains(
            "Target: fold.rs › fn alpha() { (lines 1-3) — reference only: its source is not attached. It is visible in the view above"
        ),
        "{first}"
    );
}

#[test]
fn folded_cursor_on_a_collapsed_section_is_reference_only() {
    let url = ai_stub(vec![ai_sse(&["Beta answer."])]);
    let mut m = folded_model();
    m.expanded.insert(vec![0]);
    m.rebuild();
    m.selected = header_row(&m, &[1]);
    open_ai_folded(&mut m, &url);
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let first = &m.ai.session.history()[0].content;
    // Alpha is expanded: its body is in the view.
    // Beta is the collapsed cursor target: only its
    // header line is present, its body is not, and
    // nothing is attached for it.
    assert!(first.contains("alpha_body"), "{first}");
    assert!(!first.contains("beta_body"), "{first}");
    assert!(
        first.contains(
            "Target: fold.rs › fn beta() { (lines 5-7) — reference only: its source is not attached"
        ),
        "{first}"
    );
    assert!(!first.contains("It is visible in the view above"), "{first}");
    assert!(!first.contains("```"), "{first}");
}

#[test]
fn folded_selection_of_visible_lines_attaches_nothing() {
    let url = ai_stub(vec![ai_sse(&["Selection answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::folded(&url);
    let mut m = folded_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    // Rows: 0 header, 1 alpha header, 2 body 2,
    // 3 body 3, 4 root 4, 5 beta header. Select
    // alpha's two visible body rows.
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (2, 3));
    let preview = m.ai_preview();
    assert!(
        preview.contains("selection · lines 2–3 · 0 of 2 lines attached"),
        "{preview}"
    );
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let first = &m.ai.session.history()[0].content;
    assert!(
        first.contains(
            "Target: selection, lines 2-3 (in fn alpha() {) — every selected line is visible in the view above; no source is attached"
        ),
        "{first}"
    );
    assert!(!first.contains("```"), "no duplicate block: {first}");
    // Each selected line appears exactly once in
    // the whole payload: in the view, nowhere else.
    assert_eq!(first.matches("alpha_body").count(), 1, "{first}");
    assert_eq!(ai_answers(&m), vec!["Selection answer.".to_string()]);
}

#[test]
fn folded_selection_of_a_folded_header_attaches_its_hidden_lines() {
    let url = ai_stub(vec![ai_sse(&["Header answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::folded(&url);
    let mut m = folded_model();
    set_viewport(&mut m, 80, 24, 0);
    // All folded. Rows: 0 header, 1 alpha header,
    // 2 the line-4 root row, 3 beta header. Select
    // beta's folded header: the selection is lines
    // 5–7, of which only the header line is in the
    // view — lines 6–7 attach.
    drag_rows(&mut m, 3, 3);
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (5, 7));
    let preview = m.ai_preview();
    assert!(
        preview.contains("selection · lines 5–7 · 2 of 3 lines attached"),
        "{preview}"
    );
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let first = &m.ai.session.history()[0].content;
    assert!(
        first.contains(
            "Target: selection, lines 5-7 (in fn beta() {) — 2 of 3 selected lines are attached below; the rest are visible in the view above"
        ),
        "{first}"
    );
    assert!(
        first.contains("```rust\n    beta_body();\n}\n```"),
        "the hidden lines attach as one block: {first}"
    );
    assert_eq!(first.matches("beta_body").count(), 1, "{first}");
    assert!(!first.contains("alpha_body"), "{first}");
    assert_eq!(ai_answers(&m), vec!["Header answer.".to_string()]);
}

#[test]
fn folded_file_header_cursor_targets_the_file() {
    let url = ai_stub(vec![ai_sse(&["File answer."])]);
    let mut m = folded_model();
    // The file-header row (index 0): not reachable
    // by ordinary navigation, but the target must
    // be the file itself — name + line count, no
    // source, no crash.
    m.selected = 0;
    open_ai_folded(&mut m, &url);
    let preview = m.ai_preview();
    assert!(
        preview.contains("target: file fold.rs (reference only)"),
        "{preview}"
    );
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["File answer.".to_string()]);
    let first = &m.ai.session.history()[0].content;
    assert!(
        first.contains(
            "Target: fold.rs (the whole file, 7 lines) — reference only: no source is attached"
        ),
        "{first}"
    );
    assert!(!first.contains("```"), "{first}");
}

#[test]
fn folded_gap_cursor_is_a_visible_reference() {
    let url = ai_stub(vec![ai_sse(&["Gap answer."])]);
    let mut m = folded_model();
    // The blank root line between the sections.
    m.selected = m
        .rows
        .iter()
        .position(|r| r.kind == (RowKind::RootLine { line_no: 4 }))
        .expect("the gap line has a row");
    open_ai_folded(&mut m, &url);
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let first = &m.ai.session.history()[0].content;
    assert!(
        first.contains(
            "Target: lines 4-4 (code outside any section) — reference only: its source is not attached. It is visible in the view above"
        ),
        "{first}"
    );
    assert!(!first.contains("```"), "{first}");
}

#[test]
fn folded_comments_view_sends_the_comment_rows() {
    let url = ai_stub(vec![ai_sse(&["Comment answer."])]);
    let mut m = Model::new(loaded_for("c.py", COMMENT_RICH_PY));
    press(&mut m, KeyCode::Char('m'));
    assert_eq!(m.view, ViewKind::Comments);
    // Comments rows: 0 header, 1 the line-1 root
    // row, 2 Alpha's header, 3 Beta, 4 Gamma.
    m.selected = 2;
    open_ai_folded(&mut m, &url);
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["Comment answer.".to_string()]);
    let first = &m.ai.session.history()[0].content;
    assert!(first.contains("View:\n"), "{first}");
    assert!(first.contains("2-3  Alpha section"), "{first}");
    assert!(
        first.contains(
            "Target: c.py › Alpha section (lines 2-3) — reference only: its source is not attached"
        ),
        "{first}"
    );
    // The code line under the comment is not a row
    // of the comments view and is not attached.
    assert!(!first.contains("x = 1"), "{first}");
    assert!(!first.contains("```"), "{first}");
}

#[test]
fn folded_logging_records_the_policy_in_session_start() {
    let url = ai_stub(vec![ai_sse(&["Logged answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let (home, log_dir) = ai_log_home(&url);
    // The shared logging home pins `full`; rewrite
    // its ai.toml to the folded policy (same stub,
    // same keyless shape).
    std::fs::write(
        home.join(".config").join("gev").join("ai.toml"),
        format!(
            "base_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"stub/model\"\ncontext_policy = \"folded\"\n"
        ),
    )
    .unwrap();
    let home_env = EnvRestore::set("HOME", home.as_os_str());
    let log_env = EnvRestore::set("GEV_AI_LOG_DIR", log_dir.as_os_str());
    let mut m = folded_model();
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    drop(log_env);
    assert!(m.ai.session.logger().is_some(), "logging configured → logger created");
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["Logged answer.".to_string()]);
    let first = &m.ai.session.history()[0].content;
    assert!(first.contains("View:\n"), "the folded assembly went out: {first}");
    drop(m);
    let session = only_session_dir(&log_dir);
    let events = read_log_events(&session);
    assert_eq!(events[0]["kind"], "session_start");
    assert_eq!(events[0]["context_policy"], "folded");
    std::fs::remove_dir_all(&home).ok();
}

// ------------------------------------------------
// The view context policy: the folded view and
// the question, with no cursor target at all. Only
// an explicit selection adds a target.
// ------------------------------------------------

#[test]
fn view_no_selection_sends_view_and_question_only() {
    let (url, bodies) = ai_stub_recording(vec![ai_sse(&["View answer."])]);
    let mut m = folded_model();
    m.selected = header_row(&m, &[0]);
    open_ai_view(&mut m, &url);
    // The preview names the view and the send — no
    // target segment, whatever the cursor is on.
    let preview = m.ai_preview();
    assert!(
        preview.starts_with("folded view · 4 rows · ~"),
        "{preview}"
    );
    assert!(!preview.contains("target"), "{preview}");
    assert!(
        !preview.contains("stub/model")
            && !preview.contains(" @ ")
            && !preview.contains('→'),
        "provider/model metadata removed from the preview: {preview}"
    );
    assert!(preview.contains("tokens"), "functional preview info preserved: {preview}");
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["View answer.".to_string()]);
    // The whole first message, byte for byte: the
    // view block and the document-level default
    // question — no Target line, no fence.
    let first = &m.ai.session.history()[0].content;
    assert_eq!(
        first.as_str(),
        "File: fold.rs (rust)\n\nView:\nfold.rs\n    1-3  fn alpha() {\n    4  \n    5-7  fn beta() {\n\nQuestion: Explain this file."
    );
    assert!(!first.contains("alpha_body"), "collapsed body stays out: {first}");
    assert!(!first.contains("beta_body"), "collapsed body stays out: {first}");
    // The wire body carries the same message, under
    // the view system prompt.
    let bodies = lock_unpoisoned(&bodies);
    assert_eq!(bodies.len(), 1, "one request went out");
    let body: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(body["messages"][1]["content"], first.as_str());
    let system = body["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("current folded view of the whole file"), "{system}");
    assert!(system.contains("No target is marked"), "{system}");
}

#[test]
fn view_cursor_position_does_not_change_the_payload() {
    // The crisp property of the policy: with no
    // selection, the cursor — parked on either
    // section, or clicked onto a body row — has
    // zero influence on what goes out. Three asks
    // of the same question over the same folded
    // state must produce byte-identical bodies.
    let (url, bodies) = ai_stub_recording(vec![
        ai_sse(&["One."]),
        ai_sse(&["Two."]),
        ai_sse(&["Three."]),
    ]);
    let ask = |m: &mut Model| {
        open_ai_view(m, &url);
        m.ai.input = "What does this do?".to_string();
        m.ai.input_cursor = m.ai.input.chars().count();
        press(m, KeyCode::Enter);
        ai_wait_idle(m);
        m.ai.session.history()[0].content.clone()
    };
    // Cursor on alpha's header.
    let mut m1 = folded_model();
    m1.expanded.insert(vec![0]);
    m1.rebuild();
    m1.selected = header_row(&m1, &[0]);
    let first1 = ask(&mut m1);
    // Cursor on beta's header — a different section
    // target under any cursor-based policy.
    let mut m2 = folded_model();
    m2.expanded.insert(vec![0]);
    m2.rebuild();
    m2.selected = header_row(&m2, &[1]);
    let first2 = ask(&mut m2);
    // Cursor moved by a click onto one of alpha's
    // body rows (a click there moves the cursor
    // only — no fold toggle, no view change).
    let mut m3 = folded_model();
    m3.expanded.insert(vec![0]);
    m3.rebuild();
    set_viewport(&mut m3, 80, 24, 0);
    let expanded_before = m3.expanded.clone();
    mouse_down(&mut m3, 4, 2);
    mouse_up(&mut m3, 4, 2);
    assert_eq!(m3.expanded, expanded_before, "the click changed no fold");
    assert!(
        matches!(&m3.rows[m3.selected].kind, RowKind::Body { line_no: 2, .. }),
        "the click parked the cursor on alpha's body row: {:?}",
        m3.rows[m3.selected].kind
    );
    let first3 = ask(&mut m3);
    // Identical first messages…
    assert_eq!(first1, first2);
    assert_eq!(first1, first3);
    assert!(first1.contains("View:\n"), "{first1}");
    assert!(first1.contains("    2        alpha_body();"), "{first1}");
    assert!(!first1.contains("Target:"), "no target line at all: {first1}");
    assert!(!first1.contains("beta_body"), "{first1}");
    // …and identical bytes on the wire.
    let bodies = lock_unpoisoned(&bodies);
    assert_eq!(bodies.len(), 3, "three requests went out");
    assert_eq!(bodies[0], bodies[1], "cursor on alpha vs beta");
    assert_eq!(bodies[0], bodies[2], "cursor parked vs clicked");
}

#[test]
fn view_expanded_section_shows_its_lines_in_the_view() {
    let url = ai_stub(vec![ai_sse(&["Expanded answer."])]);
    let mut m = folded_model();
    m.expanded.insert(vec![0]);
    m.rebuild();
    m.selected = header_row(&m, &[1]);
    open_ai_view(&mut m, &url);
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let first = &m.ai.session.history()[0].content;
    // Alpha's body lines ride along as numbered
    // view rows; beta stays collapsed and hidden;
    // and there is no target line of any kind.
    assert!(first.contains("    2        alpha_body();"), "{first}");
    assert!(first.contains("    3    }"), "{first}");
    assert!(!first.contains("beta_body"), "{first}");
    assert!(!first.contains("Target:"), "{first}");
    assert!(!first.contains("```"), "nothing is attached: {first}");
}

#[test]
fn view_selection_of_visible_lines_attaches_nothing() {
    let url = ai_stub(vec![ai_sse(&["Selection answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::view(&url);
    let mut m = folded_model();
    set_viewport(&mut m, 80, 24, 0);
    m.expanded.insert(vec![0]);
    m.rebuild();
    // Select alpha's two visible body rows: the
    // selection segment of the preview is the
    // folded policy's, and nothing attaches.
    drag_rows(&mut m, 2, 3);
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    let preview = m.ai_preview();
    assert!(
        preview.contains("selection · lines 2–3 · 0 of 2 lines attached"),
        "{preview}"
    );
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let first = &m.ai.session.history()[0].content;
    assert!(
        first.contains(
            "Target: selection, lines 2-3 (in fn alpha() {) — every selected line is visible in the view above; no source is attached"
        ),
        "{first}"
    );
    assert!(!first.contains("```"), "no duplicate block: {first}");
    assert_eq!(first.matches("alpha_body").count(), 1, "{first}");
    assert!(first.contains("Question: Explain these lines."), "{first}");
}

#[test]
fn view_selection_of_a_folded_header_attaches_its_hidden_lines() {
    let url = ai_stub(vec![ai_sse(&["Header answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let _home = TempAiHome::view(&url);
    let mut m = folded_model();
    set_viewport(&mut m, 80, 24, 0);
    // All folded; select beta's folded header (row
    // 3): lines 5–7, of which only the header line
    // is in the view — lines 6–7 attach, exactly as
    // under the folded policy.
    drag_rows(&mut m, 3, 3);
    press(&mut m, KeyCode::Char('a'));
    assert!(m.ai.open);
    let target = m.ai.target.as_ref().expect("a target");
    assert!(target.selection);
    assert_eq!((target.start_line, target.end_line), (5, 7));
    let preview = m.ai_preview();
    assert!(
        preview.contains("selection · lines 5–7 · 2 of 3 lines attached"),
        "{preview}"
    );
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    let first = &m.ai.session.history()[0].content;
    assert!(
        first.contains(
            "Target: selection, lines 5-7 (in fn beta() {) — 2 of 3 selected lines are attached below; the rest are visible in the view above"
        ),
        "{first}"
    );
    assert!(first.contains("```rust\n    beta_body();\n}\n```"), "{first}");
    assert_eq!(first.matches("beta_body").count(), 1, "{first}");
    assert!(!first.contains("alpha_body"), "{first}");
}

#[test]
fn view_logging_records_a_document_target() {
    let url = ai_stub(vec![ai_sse(&["Logged answer."])]);
    let _home_guard = lock_unpoisoned(&HOME_LOCK);
    let (home, log_dir) = ai_log_home(&url);
    // The shared logging home pins `full`; rewrite
    // its ai.toml to the view policy.
    std::fs::write(
        home.join(".config").join("gev").join("ai.toml"),
        format!(
            "base_url = \"{url}\"\napi_key_env = \"\"\nmodel = \"stub/model\"\ncontext_policy = \"view\"\n"
        ),
    )
    .unwrap();
    let home_env = EnvRestore::set("HOME", home.as_os_str());
    let log_env = EnvRestore::set("GEV_AI_LOG_DIR", log_dir.as_os_str());
    let mut m = folded_model();
    // Park the cursor on beta: the log must still
    // record a document ask — no ranges, no
    // breadcrumb.
    m.selected = header_row(&m, &[1]);
    press(&mut m, KeyCode::Char('a'));
    drop(home_env);
    drop(log_env);
    assert!(m.ai.session.logger().is_some(), "logging configured → logger created");
    press(&mut m, KeyCode::Enter);
    ai_wait_idle(&mut m);
    assert_eq!(ai_answers(&m), vec!["Logged answer.".to_string()]);
    drop(m);
    let session = only_session_dir(&log_dir);
    let events = read_log_events(&session);
    assert_eq!(events[0]["kind"], "session_start");
    assert_eq!(events[0]["context_policy"], "view");
    let turn = events
        .iter()
        .find(|e| e["kind"] == "turn_start")
        .expect("a turn_start event");
    assert_eq!(turn["target"]["kind"], "document");
    assert_eq!(turn["target"]["ranges"], serde_json::json!([]));
    assert_eq!(turn["target"]["breadcrumb"], "");
    std::fs::remove_dir_all(&home).ok();
}

use super::super::ai_panel::AiEntry;
use super::super::render::{row_line, with_clip_marker};
use super::*;
use crate::model::RowKind;
use std::borrow::Cow;

#[test]
fn clip_marker_absent_when_the_line_fits() {
    let row = plain_row("abc", RowKind::RootLine { line_no: 1 });
    let marked = with_clip_marker(&row, 10);
    assert!(matches!(marked, Cow::Borrowed(_)), "no copy, no marker");
    assert_eq!(marked.text, "abc");
}

#[test]
fn clip_marker_absent_when_the_line_exactly_fills_the_width() {
    // Exactly at the width is NOT clipped: the boundary
    // case — every glyph is visible, so no marker.
    let row = plain_row(
        "abcde",
        RowKind::Body {
            line_no: 1,
            owner: vec![0],
        },
    );
    let marked = with_clip_marker(&row, 5);
    assert!(matches!(marked, Cow::Borrowed(_)));
    assert_eq!(marked.text, "abcde");
}

#[test]
fn clip_marker_replaces_the_last_visible_cell_when_one_over() {
    // One cell over the width IS clipped: the marker
    // takes the last visible cell, the row's display
    // width is exactly the frame width, and the model
    // row itself is untouched.
    let row = plain_row(
        "abcdef",
        RowKind::Body {
            line_no: 1,
            owner: vec![0],
        },
    );
    let marked = with_clip_marker(&row, 5);
    assert_eq!(marked.text, "abcd…");
    assert_eq!(row.text, "abcdef", "the model row never changes");
}

#[test]
fn clip_marker_on_a_section_header_row() {
    let row = plain_row(
        "1 ▶ | a very long section description here",
        RowKind::Section {
            head: vec![0],
            depth: 1,
        },
    );
    let marked = with_clip_marker(&row, 20);
    assert_eq!(marked.text, "1 ▶ | a very long s…");
    assert_eq!(marked.text.chars().count(), 20);
}

#[test]
fn clip_marker_on_a_root_line_row() {
    let row = plain_row(
        "7   | a root line that runs well past the frame edge",
        RowKind::RootLine { line_no: 7 },
    );
    let marked = with_clip_marker(&row, 16);
    assert_eq!(marked.text, "7   | a root li…");
    assert_eq!(marked.text.chars().count(), 16);
}

#[test]
fn clip_marker_never_splits_a_wide_glyph_at_the_boundary() {
    // 文 is two cells wide. At width 5 the first 文 fits
    // whole before the marker's cell; the second would
    // straddle the boundary and is dropped whole.
    let row = plain_row("ab文文x", RowKind::RootLine { line_no: 1 });
    let marked = with_clip_marker(&row, 5);
    assert_eq!(marked.text, "ab文…");
    // A wide glyph starting in the last kept cell leaves
    // a one-cell gap: it is padded, so the marker still
    // lands exactly in the last visible cell.
    let row = plain_row("abc文x", RowKind::RootLine { line_no: 1 });
    let marked = with_clip_marker(&row, 5);
    assert_eq!(marked.text, "abc …");
}

#[test]
fn clip_marker_clamps_highlight_spans_to_the_kept_prefix() {
    use crate::highlight::Group;
    let mut row = plain_row(
        "abcdefghij",
        RowKind::Body {
            line_no: 1,
            owner: vec![0],
        },
    );
    row.spans = vec![
        (1, 3, Group::Keyword),  // fully kept
        (3, 9, Group::String),   // crosses the boundary: clamped
        (8, 10, Group::Comment), // past the boundary: dropped
    ];
    let marked = with_clip_marker(&row, 6);
    assert_eq!(marked.text, "abcde…");
    assert_eq!(
        marked.spans,
        vec![(1, 3, Group::Keyword), (3, 5, Group::String)]
    );
    // The marked row still renders through `row_line`
    // without panicking on its span slicing.
    let line = row_line(&marked, false, &Theme::built_in());
    let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    assert_eq!(rendered, "abcde…");
}

#[test]
fn row_line_reverses_exactly_the_rows_selection_range() {
    use ratatui::style::Modifier;

    use crate::highlight::Group;

    let mut row = plain_row("hello world", RowKind::Edit { index: 0 });
    row.spans = vec![(0, 5, Group::Keyword)];
    row.reversed = Some((3, 8));
    let line = row_line(&row, false, &Theme::built_in());
    // The keyword run is cut at the overlay boundary,
    // and REVERSED covers exactly chars 3..8 — over
    // the styled run and the plain run alike.
    let runs: Vec<(&str, bool)> = line
        .spans
        .iter()
        .map(|s| {
            (
                s.content.as_ref(),
                s.style.add_modifier.contains(Modifier::REVERSED),
            )
        })
        .collect();
    assert_eq!(
        runs,
        vec![
            ("hel", false),
            ("lo", true),
            (" wo", true),
            ("rld", false),
        ]
    );
}

#[test]
fn row_line_selection_reversal_keeps_a_backgrounded_spans_background() {
    use ratatui::style::{Color, Modifier};

    use crate::highlight::Group;

    // A theme whose keyword style carries a background.
    let loaded_theme = crate::theme::load_from_str(
        "[highlight]\nkeyword = { color = \"dark-gray\", background = \"#1a1a2e\" }\n",
        None,
    );
    let mut row = plain_row(
        "hello world",
        RowKind::Body {
            line_no: 1,
            owner: vec![0],
        },
    );
    row.spans = vec![(0, 5, Group::Keyword)];
    let line = row_line(&row, true, &loaded_theme.theme);
    // The selected keyword run keeps its fg and bg, with
    // REVERSED added over them.
    let keyword = &line.spans[0];
    assert_eq!(keyword.content.as_ref(), "hello");
    assert_eq!(keyword.style.fg, Some(Color::DarkGray));
    assert_eq!(keyword.style.bg, Some(Color::Rgb(0x1a, 0x1a, 0x2e)));
    assert!(keyword.style.add_modifier.contains(Modifier::REVERSED));
}

#[test]
fn shift_arrows_extend_typing_replaces_and_save_is_byte_exact() {
    let (mut m, path) = temp_model("seltype", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    // Select "fn" (the buffer cursor starts at (0,0)).
    press_shift(&mut m, KeyCode::Right);
    press_shift(&mut m, KeyCode::Right);
    let edit = m.edit.as_ref().unwrap();
    assert_eq!(edit.selection_range(), Some(((0, 0), (0, 2))));
    assert!(!edit.dirty, "selecting is not a mutation");
    // The rendered edit row carries the overlay on
    // exactly those cells (prefix is 6 chars here).
    let edit_row = m
        .rows
        .iter()
        .find(|r| matches!(r.kind, RowKind::Edit { index: 0 }))
        .expect("the buffer's first row renders");
    assert_eq!(edit_row.reversed, Some((6, 8)));
    // Typing replaces the selection.
    press(&mut m, KeyCode::Char('F'));
    let edit = m.edit.as_ref().unwrap();
    assert_eq!(edit.lines[0].text, "F a() {");
    assert!(!edit.has_selection());
    // And the save lands byte-exact.
    press_ctrl_s(&mut m);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"F a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n"
    );
    // Save-and-stay continues on a FRESH buffer: the
    // selection does not survive the refresh.
    let edit = m.edit.as_ref().expect("still editing after save");
    assert!(!edit.has_selection());
    assert_eq!(m.status.as_deref(), Some("saved"));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn shift_down_selects_across_lines_and_backspace_deletes_the_range() {
    let (mut m, path) = temp_model("seldel", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    // Shift+Down extends by a display row (no wrap in
    // this harness: a display row is a line) — the
    // selection covers line 0 and its line break.
    press_shift(&mut m, KeyCode::Down);
    let edit = m.edit.as_ref().unwrap();
    assert_eq!(edit.selection_range(), Some(((0, 0), (1, 0))));
    // Backspace removes the whole range, not one char:
    // line 1's text becomes the buffer's first line.
    press(&mut m, KeyCode::Backspace);
    let edit = m.edit.as_ref().unwrap();
    assert_eq!(edit.lines[0].text, "    x();");
    assert!(!edit.has_selection());
    press_ctrl_s(&mut m);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"    x();\n}\n\nfn b() {\n    y();\n}\n"
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn ctrl_shift_arrows_select_words_ctrl_backspace_deletes_and_save_is_byte_exact() {
    let (mut m, path) = temp_model("wordops", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    // Buffer line 0 is "fn a() {": Ctrl+Shift+Right
    // from its start selects exactly "fn".
    press_ctrl_shift(&mut m, KeyCode::Right);
    let edit = m.edit.as_ref().unwrap();
    assert_eq!(edit.selection_range(), Some(((0, 0), (0, 2))));
    assert!(!edit.dirty, "word-selecting is not a mutation");
    // Plain Ctrl+Right collapses the selection and
    // moves by words: "a" ends at col 4.
    press_ctrl(&mut m, KeyCode::Right);
    let edit = m.edit.as_ref().unwrap();
    assert!(!edit.has_selection());
    assert_eq!((edit.cursor_line, edit.cursor_col), (0, 4));
    // Ctrl+Backspace (crossterm form: Backspace with
    // CONTROL) deletes back to the word-left target:
    // from just after "a" that is the word's start, so
    // exactly "a" goes.
    press_ctrl(&mut m, KeyCode::Backspace);
    let edit = m.edit.as_ref().unwrap();
    assert_eq!(edit.lines[0].text, "fn () {");
    assert_eq!((edit.cursor_line, edit.cursor_col), (0, 3));
    assert!(edit.dirty);
    press_ctrl_s(&mut m);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"fn () {\n    x();\n}\n\nfn b() {\n    y();\n}\n"
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn mouse_click_places_the_cursor_collapses_and_typing_lands_there() {
    let (mut m, path) = temp_model("mousetype", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    set_viewport(&mut m, 80, 24, 0);
    // A keyboard selection first: the click must collapse it.
    press_shift(&mut m, KeyCode::Right);
    press_shift(&mut m, KeyCode::Right);
    assert_eq!(
        m.edit.as_ref().unwrap().selection_range(),
        Some(((0, 0), (0, 2)))
    );
    // Buffer line 1 ("    x();") renders on row 2; its
    // 'x' sits at display col 12 (prefix 8 + 4 spaces).
    mouse_down(&mut m, 12, 2);
    mouse_up(&mut m, 12, 2);
    assert_eq!(edit_cursor(&m), (1, 4));
    assert!(!m.edit.as_ref().unwrap().has_selection());
    assert!(!m.edit.as_ref().unwrap().dirty, "a click is not a mutation");
    // Typing lands at the clicked position, and the
    // save is byte-exact.
    press(&mut m, KeyCode::Char('y'));
    assert_eq!(m.edit.as_ref().unwrap().lines[1].text, "    yx();");
    press_ctrl_s(&mut m);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"fn a() {\n    yx();\n}\n\nfn b() {\n    y();\n}\n"
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn mouse_presses_off_the_block_are_ignored_and_below_the_content_clamps_to_the_end() {
    let (mut m, path) = temp_model("mouseignore", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    set_viewport(&mut m, 80, 24, 0);
    mouse_down(&mut m, 12, 2);
    mouse_up(&mut m, 12, 2);
    assert_eq!(edit_cursor(&m), (1, 4));
    // The file header (row 0): ignored.
    mouse_down(&mut m, 6, 0);
    mouse_up(&mut m, 6, 0);
    assert_eq!(edit_cursor(&m), (1, 4));
    // The next section's title row: ignored — no fold
    // toggle, no cursor move (edit mode never folds).
    let b_row = m
        .rows
        .iter()
        .position(|r| matches!(&r.kind, RowKind::Section { head, .. } if *head == vec![1]))
        .expect("section b's title row is visible below the buffer");
    let rows_before = m.rows.len();
    mouse_down(&mut m, 6, b_row as u16);
    mouse_up(&mut m, 6, b_row as u16);
    assert_eq!(edit_cursor(&m), (1, 4));
    assert_eq!(m.rows.len(), rows_before);
    // The status line (the viewport's last row): ignored.
    mouse_down(&mut m, 6, 23);
    mouse_up(&mut m, 6, 23);
    assert_eq!(edit_cursor(&m), (1, 4));
    // Blank space below the last model row, inside the
    // viewport: clamps to the buffer's end (the
    // trailing blank line, index 3).
    mouse_down(&mut m, 6, 10);
    mouse_up(&mut m, 6, 10);
    assert_eq!(edit_cursor(&m), (3, 0));
    assert!(!m.edit.as_ref().unwrap().dirty);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn mouse_drag_selects_across_lines_and_release_ends_the_drag() {
    let (mut m, path) = temp_model("mousedrag", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    set_viewport(&mut m, 80, 24, 0);
    // Press at line 0's first cell (row 1, col 6), drag
    // into line 1 (row 2; col 10 is char 2 of it).
    mouse_down(&mut m, 6, 1);
    mouse_drag(&mut m, 10, 2);
    assert_eq!(
        m.edit.as_ref().unwrap().selection_range(),
        Some(((0, 0), (1, 2)))
    );
    // Dragging back shrinks the selection to the pointer.
    mouse_drag(&mut m, 7, 1);
    assert_eq!(
        m.edit.as_ref().unwrap().selection_range(),
        Some(((0, 0), (0, 1)))
    );
    mouse_up(&mut m, 7, 1);
    // A drag event with no press behind it does nothing.
    mouse_drag(&mut m, 12, 2);
    assert_eq!(
        m.edit.as_ref().unwrap().selection_range(),
        Some(((0, 0), (0, 1)))
    );
    let edit = m.edit.as_ref().unwrap();
    assert!(!edit.dirty, "dragging is selection state");
    assert_eq!(edit.version, 0);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn mouse_drag_across_a_wrap_boundary_selects_into_the_same_line() {
    let src = "fn abcdefghij() {\n    x();\n}\n";
    let (mut m, path) = temp_model("mousewrap", src);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    // 16 columns: line 0 (18 chars, prefix 6) wraps
    // into segments [0,10) and [10,18) on two rows.
    set_viewport(&mut m, 16, 12, 0);
    let block = m
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::Edit { .. }))
        .expect("the edit block renders");
    mouse_down(&mut m, 6, block as u16);
    // The continuation row, 5 cells into the segment:
    // char 10 + 5 = 15 of the same logical line.
    mouse_drag(&mut m, 11, (block + 1) as u16);
    assert_eq!(
        m.edit.as_ref().unwrap().selection_range(),
        Some(((0, 0), (0, 15)))
    );
    mouse_up(&mut m, 11, (block + 1) as u16);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn mouse_double_click_selects_the_whole_edit_line() {
    let (mut m, path) = temp_model("mousedbl", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    set_viewport(&mut m, 80, 24, 0);
    click_at(&mut m, 9, 1);
    assert!(!m.edit.as_ref().unwrap().has_selection());
    click_at(&mut m, 10, 1);
    assert_eq!(
        m.edit.as_ref().unwrap().selection_range(),
        Some(((0, 0), (1, 0)))
    );
    press(&mut m, KeyCode::Backspace);
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "    x();");
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn mouse_wheel_scrolls_the_edit_viewport_without_moving_the_cursor() {
    let src = format!("fn a() {{\n{}}}", "    x();\n".repeat(20));
    let (mut m, path) = temp_model("mousewheel", &src);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    set_viewport(&mut m, 80, 5, 0);
    m.scroll = 0; // edit entry left it at 1 (unit-height viewport then)
    mouse(&mut m, MouseEventKind::ScrollDown, 10, 2);
    assert_eq!(m.scroll, 3, "the wheel scrolls by display rows");
    assert_eq!(
        edit_cursor(&m),
        (0, 0),
        "the cursor does not follow the wheel"
    );
    assert!(!m.edit.as_ref().unwrap().has_selection());
    mouse(&mut m, MouseEventKind::ScrollUp, 10, 2);
    assert_eq!(m.scroll, 0);
    assert!(!m.edit.as_ref().unwrap().dirty);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn wheel_over_the_outline_scrolls_it_while_the_ai_panel_is_open() {
    // Many sections, so the outline has rows to scroll:
    // 20 functions at 3 lines each, no gaps.
    let mut src = String::new();
    for i in 0..20 {
        src.push_str(&format!("fn f{i}() {{\n    x();\n}}\n"));
    }
    let (mut m, path) = temp_model("panelwheel", &src);
    set_viewport(&mut m, 80, 24, 0);
    open_ai(&mut m, "http://127.0.0.1:9");
    // Chrome-off 24-row viewport, 16-row panel: the
    // outline occupies rows 0..8, the panel rows 8..24.
    assert_eq!(m.content_height(), 8, "test geometry: outline height");
    // A transcript tall enough to scroll (40 one-line
    // notices against a dozen visible rows), drawn once
    // so the panel's scroll arithmetic has its inputs.
    for i in 0..40 {
        m.ai.entries.push(AiEntry::Notice(format!("note {i:02}")));
    }
    let _ = draw_text(&mut m, 80, 24);
    // Wheel down over the panel until the transcript
    // sticks to its bottom (the state a live panel is
    // in after an answer), then draw the bottom frame.
    for _ in 0..30 {
        mouse(&mut m, MouseEventKind::ScrollDown, 10, 20);
    }
    let frame = draw_text(&mut m, 80, 24);
    let panel_before = frame[8..24].to_vec();
    assert!(
        panel_before.iter().any(|l| l.contains("note 39")),
        "the transcript starts at its bottom: {panel_before:?}"
    );
    // Wheel over the panel: the transcript scrolls up,
    // the outline does not move.
    mouse(&mut m, MouseEventKind::ScrollUp, 10, 20);
    assert_eq!(m.scroll, 0, "a panel wheel does not scroll the outline");
    let frame = draw_text(&mut m, 80, 24);
    assert_ne!(
        frame[8..24],
        panel_before[..],
        "a panel wheel scrolls the transcript"
    );
    let panel_scrolled = frame[8..24].to_vec();
    let outline_scrolled = frame[0..8].to_vec();
    // Wheel over the outline: the view scrolls, the
    // transcript does not, and the cursor stays put.
    let selected = m.selected;
    mouse(&mut m, MouseEventKind::ScrollDown, 10, 2);
    assert_eq!(m.scroll, 3, "the outline scrolls under the open panel");
    assert_eq!(m.selected, selected, "the cursor does not follow the wheel");
    let frame = draw_text(&mut m, 80, 24);
    assert_eq!(
        frame[8..24],
        panel_scrolled[..],
        "an outline wheel does not scroll the transcript"
    );
    assert_ne!(
        frame[0..8],
        outline_scrolled[..],
        "the outline's visible rows moved"
    );
    mouse(&mut m, MouseEventKind::ScrollUp, 10, 2);
    assert_eq!(m.scroll, 0, "the outline scrolls back up");
    let frame = draw_text(&mut m, 80, 24);
    assert_eq!(frame[8..24], panel_scrolled[..], "transcript still parked");
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn wheel_over_the_outline_scrolls_it_while_the_ai_panel_is_open_framed() {
    // The same routing under the default framed theme
    // (the geometry a real terminal runs): 24 rows at
    // y=0 — border row 0, outline rows 1..6, panel rows
    // 6..22, footer row 22, border row 23.
    let mut src = String::new();
    for i in 0..20 {
        src.push_str(&format!("fn f{i}() {{\n    x();\n}}\n"));
    }
    let (mut m, path) = temp_model("panelwheelframed", &src);
    set_viewport_framed(&mut m, 80, 24, 0);
    open_ai(&mut m, "http://127.0.0.1:9");
    assert_eq!(m.content_height(), 5, "test geometry: framed outline height");
    for i in 0..40 {
        m.ai.entries.push(AiEntry::Notice(format!("note {i:02}")));
    }
    let _ = draw_text(&mut m, 80, 24);
    for _ in 0..30 {
        mouse(&mut m, MouseEventKind::ScrollDown, 10, 20);
    }
    let frame = draw_text(&mut m, 80, 24);
    let panel_before = frame[6..22].to_vec();
    assert!(
        panel_before.iter().any(|l| l.contains("note 39")),
        "the transcript starts at its bottom: {panel_before:?}"
    );
    // Wheel over the outline (row 2, inside the border):
    // the view scrolls, the transcript does not.
    mouse(&mut m, MouseEventKind::ScrollDown, 10, 2);
    assert_eq!(m.scroll, 3, "the framed outline scrolls under the open panel");
    let frame = draw_text(&mut m, 80, 24);
    assert_eq!(
        frame[6..22],
        panel_before[..],
        "an outline wheel does not scroll the transcript (framed)"
    );
    mouse(&mut m, MouseEventKind::ScrollUp, 10, 2);
    assert_eq!(m.scroll, 0, "the framed outline scrolls back up");
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn panel_open_wheel_ignores_frame_chrome() {
    let src = "fn f() {\n    x();\n}\n".repeat(20);
    let (mut m, path) = temp_model("panelwheelchrome", &src);
    set_viewport_framed(&mut m, 80, 24, 0);
    open_ai(&mut m, "http://127.0.0.1:9");
    for i in 0..40 {
        m.ai.entries.push(AiEntry::Notice(format!("note {i:02}")));
    }
    let _ = draw_text(&mut m, 80, 24);
    mouse(&mut m, MouseEventKind::ScrollUp, 10, 12);
    let before = draw_text(&mut m, 80, 24);
    mouse(&mut m, MouseEventKind::ScrollDown, 10, 0);
    mouse(&mut m, MouseEventKind::ScrollDown, 0, 2);
    mouse(&mut m, MouseEventKind::ScrollDown, 10, 22);
    assert_eq!(draw_text(&mut m, 80, 24), before);
    std::fs::remove_file(path).expect("temp file is cleaned up");
}

#[test]
fn panel_open_wheel_reaches_the_whole_outline_when_panel_is_hidden() {
    let src = "fn f() {\n    x();\n}\n".repeat(20);
    let (mut m, path) = temp_model("panelwheelhidden", &src);
    set_viewport(&mut m, 80, 24, 0);
    open_ai(&mut m, "http://127.0.0.1:9");
    let _ = draw_text(&mut m, 80, 24);
    assert!(m.ai.outer_rect.is_some());

    // With only two content rows, the renderer gives both to the outline.
    let _ = draw_text(&mut m, 80, 2);
    mouse(&mut m, MouseEventKind::ScrollDown, 10, 1);
    assert_eq!(m.content_height(), 2);
    assert_eq!(m.scroll, 3);
    assert!(m.ai.outer_rect.is_none());
    std::fs::remove_file(path).expect("temp file is cleaned up");
}

#[test]
fn keyboard_paging_moves_each_panes_scrollbar_independently() {
    let src = "fn f() {\n    x();\n}\n".repeat(20);
    let (mut m, path) = temp_model("panepaging", &src);
    set_viewport(&mut m, 80, 24, 0);
    open_ai(&mut m, "http://127.0.0.1:9");
    m.ai.input = "draft".into();
    m.ai.input_cursor = 5;
    for i in 0..20 {
        m.ai.entries.push(AiEntry::Notice(format!("note {i:02}")));
    }

    let before = draw_text(&mut m, 80, 24);
    let panel = m.ai.outer_rect.unwrap();
    let start = panel.y as usize + 1;
    let end = panel.bottom() as usize - 2;
    let track = |rows: &[String]| -> String {
        rows.iter().filter_map(|row| row.chars().last()).collect()
    };
    let outline_before = track(&before[..panel.y as usize]);
    let transcript_before = track(&before[start..end]);
    assert!(outline_before.contains('█') && outline_before.contains('│'));
    assert!(transcript_before.contains('█') && transcript_before.contains('│'));

    let selected = m.selected;
    m.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::ALT));
    assert_eq!(m.scroll, m.content_height());
    let paged_outline = draw_text(&mut m, 80, 24);
    assert_ne!(track(&paged_outline[..panel.y as usize]), outline_before);
    assert_eq!(&paged_outline[start..end], &before[start..end]);

    press(&mut m, KeyCode::PageDown);
    let paged_panel = draw_text(&mut m, 80, 24);
    assert_ne!(track(&paged_panel[start..end]), transcript_before);
    assert_eq!(
        &paged_panel[..panel.y as usize],
        &paged_outline[..panel.y as usize]
    );
    press(&mut m, KeyCode::PageUp);
    m.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::ALT));
    assert_eq!(draw_text(&mut m, 80, 24), before);
    assert_eq!(m.selected, selected);
    assert_eq!(m.ai.input, "draft");
    assert_eq!(m.ai.input_cursor, 5);
    std::fs::remove_file(path).expect("temp file is cleaned up");
}

#[test]
fn wheel_routing_follows_the_drawn_panel_top_not_the_computed_one() {
    // Regression pin for Jojo's Windows report
    // (2026-12-11): the first routing recomputed the
    // outline/panel boundary from the terminal size and
    // the panel-height formula, and in his real layout
    // that boundary landed well above the drawn panel —
    // only the outline's top slice scrolled, and a wheel
    // at the bottom of the code view went to the
    // transcript, which sat at its bottom, so nothing
    // visibly moved. The routing must follow the panel's
    // DRAWN top (recorded at the last draw), whatever
    // the formula would say.
    let mut src = String::new();
    for i in 0..20 {
        src.push_str(&format!("fn f{i}() {{\n    x();\n}}\n"));
    }
    let (mut m, path) = temp_model("panelwheeldrawn", &src);
    set_viewport(&mut m, 80, 24, 0);
    open_ai(&mut m, "http://127.0.0.1:9");
    for i in 0..40 {
        m.ai.entries.push(AiEntry::Notice(format!("note {i:02}")));
    }
    let _ = draw_text(&mut m, 80, 24);
    // Drawn geometry (chrome-off, 24 rows): outline
    // rows 0..8, panel rows 8..24.
    let drawn_top = m.ai.outer_rect.expect("the panel was drawn").y;
    assert_eq!(drawn_top, 8, "test geometry: drawn panel top");
    for _ in 0..30 {
        mouse(&mut m, MouseEventKind::ScrollDown, 10, 20);
    }
    let frame = draw_text(&mut m, 80, 24);
    let panel_bottom = frame[8..24].to_vec();
    // Corrupt the formula's inputs: a 10-row terminal
    // height makes panel_rows() 5, so the computed
    // outline would run to row 19 — row 12 would be
    // "outline" by formula but is panel on screen.
    m.term_size = (80, 10);
    assert_eq!(m.panel_rows(), 5, "the formula now disagrees with the draw");
    mouse(&mut m, MouseEventKind::ScrollUp, 10, 12);
    assert_eq!(m.scroll, 0, "row 12 is drawn panel: the outline must not scroll");
    // Restore and redraw: the wheel went to the
    // transcript, which scrolled up off its bottom.
    m.term_size = (80, 42);
    let frame = draw_text(&mut m, 80, 24);
    assert_ne!(
        frame[8..24],
        panel_bottom[..],
        "row 12's wheel scrolled the transcript"
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn mouse_drag_past_the_viewport_edge_auto_scrolls_one_row_per_event() {
    let src = format!("fn a() {{\n{}}}", "    x();\n".repeat(20));
    let (mut m, path) = temp_model("mouseedge", &src);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    // A 5-row viewport at y=5; the status line takes
    // its last row, so 4 content rows are visible.
    set_viewport(&mut m, 80, 5, 5);
    // (Edit entry left the scroll at 1: its viewport
    // was unit-height at that point.)
    m.scroll = 0;
    // Press on the first buffer row (row index 1,
    // screen row 5 + 1).
    mouse_down(&mut m, 6, 6);
    assert_eq!(edit_cursor(&m), (0, 0));
    // Drag below the viewport: one row of scroll, and
    // the active end lands on the last visible buffer
    // row (row index 4 = buffer line 3).
    mouse_drag(&mut m, 6, 10);
    assert_eq!(m.scroll, 1);
    assert_eq!(
        m.edit.as_ref().unwrap().selection_range(),
        Some(((0, 0), (3, 0)))
    );
    // Drag above the viewport: scrolls back, and the
    // active end returns to the first visible buffer
    // row — the selection empties onto the anchor.
    mouse_drag(&mut m, 6, 4);
    assert_eq!(m.scroll, 0);
    assert_eq!(edit_cursor(&m), (0, 0));
    assert!(!m.edit.as_ref().unwrap().has_selection());
    mouse_up(&mut m, 6, 4);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn mouse_click_works_in_a_create_session() {
    let path =
        std::env::temp_dir().join(format!("gev-mouse-create-{}.rs", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let display = path.to_string_lossy().into_owned();
    let mut m = Model::create_session(display, LoadedTheme::built_in(), false);
    set_viewport(&mut m, 80, 24, 0);
    type_str(&mut m, "fn x() {}");
    // Click before 'x' (char 3 -> display col 9, row 1)
    // and type: the insertion lands at the click.
    mouse_down(&mut m, 9, 1);
    mouse_up(&mut m, 9, 1);
    assert_eq!(edit_cursor(&m), (0, 3));
    press(&mut m, KeyCode::Char('y'));
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "fn yx() {}");
    let _ = std::fs::remove_file(&path);
}

// ----- Editing fine-tuning, item 4: clipboard -----

#[test]
fn ctrl_c_copies_without_touching_the_buffer_dirty_state_or_selection() {
    let (mut m, path) = temp_model("clipcopy", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press_shift(&mut m, KeyCode::Right);
    press_shift(&mut m, KeyCode::Right);
    let before = m.edit.as_ref().unwrap();
    assert_eq!(before.selection_range(), Some(((0, 0), (0, 2))));
    assert!(!before.dirty);
    assert_eq!(before.version, 0);

    press_ctrl(&mut m, KeyCode::Char('c'));

    let edit = m.edit.as_ref().expect("Ctrl+C stays in edit mode");
    assert_eq!(edit.pending, None, "Ctrl+C must not start the discard flow");
    assert_eq!(edit.lines[0].text, "fn a() {");
    assert!(!edit.dirty);
    assert_eq!(edit.version, 0);
    assert_eq!(edit.selection_range(), Some(((0, 0), (0, 2))));
    assert_eq!(m.status.as_deref(), Some("copied 2 chars"));
    assert_eq!(
        m.take_clipboard_osc52().as_deref(),
        Some("\x1b]52;c;Zm4=\x07")
    );
    assert_eq!(m.take_clipboard_osc52(), None, "the payload is taken once");
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn copy_and_cut_with_no_selection_are_status_noops() {
    let (mut m, path) = temp_model("clipnone", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    for code in [KeyCode::Char('c'), KeyCode::Char('x')] {
        press_ctrl(&mut m, code);
        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.lines[0].text, "fn a() {");
        assert!(!edit.dirty);
        assert_eq!(edit.version, 0);
        assert_eq!(edit.pending, None);
        assert_eq!(m.status.as_deref(), Some("nothing selected"));
        assert_eq!(m.take_clipboard_osc52(), None);
    }
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn ctrl_x_cuts_with_one_bump_and_the_save_is_byte_exact() {
    let (mut m, path) = temp_model("clipcut", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press_shift(&mut m, KeyCode::Right);
    press_shift(&mut m, KeyCode::Right);

    press_ctrl(&mut m, KeyCode::Char('x'));

    let edit = m.edit.as_ref().unwrap();
    assert_eq!(edit.lines[0].text, " a() {");
    assert!(edit.dirty);
    assert_eq!(edit.version, 1, "the cut is one mutation");
    assert!(!edit.has_selection());
    assert_eq!(m.status.as_deref(), Some("cut 2 chars"));
    assert_eq!(
        m.take_clipboard_osc52().as_deref(),
        Some("\x1b]52;c;Zm4=\x07")
    );
    press_ctrl_s(&mut m);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b" a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n"
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn view_mode_esc_quits_and_ctrl_c_is_a_noop() {
    let mut m = two_root_model();
    let quit = m.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(!quit, "view-mode Ctrl+C no longer quits");
    assert!(
        !m.compact,
        "view-mode Ctrl+C must not reach the plain-c arm"
    );
    assert!(m.edit.is_none());
    let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(quit, "view-mode Esc quits like q");
}

#[test]
fn clipboard_keys_are_inert_while_a_reload_confirmation_is_pending() {
    let (mut m, path) = temp_model("clipreloadpending", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press_shift(&mut m, KeyCode::Right);
    press(&mut m, KeyCode::Char('x'));
    std::fs::write(&path, "fn ext() {\n    z();\n}\n").expect("external rewrite");
    press_ctrl_s(&mut m);
    assert_eq!(
        m.edit.as_ref().unwrap().pending,
        Some(crate::edit::Pending::Reload)
    );
    let status = m.status.clone();
    for code in [KeyCode::Char('c'), KeyCode::Char('x')] {
        press_ctrl(&mut m, code);
        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.pending, Some(crate::edit::Pending::Reload));
        assert_eq!(m.status, status, "an inert key must not dismiss the offer");
        assert!(edit.lines[0].text.starts_with('x'));
        assert_eq!(m.take_clipboard_osc52(), None);
    }
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn clipboard_keys_are_inert_while_a_discard_confirmation_is_pending() {
    let (mut m, path) = temp_model("clipdiscardpending", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('x'));
    press(&mut m, KeyCode::Esc);
    assert_eq!(
        m.edit.as_ref().unwrap().pending,
        Some(crate::edit::Pending::Discard)
    );
    for code in [KeyCode::Char('c'), KeyCode::Char('x')] {
        press_ctrl(&mut m, code);
        let edit = m.edit.as_ref().unwrap();
        assert_eq!(edit.pending, Some(crate::edit::Pending::Discard));
        assert!(edit.lines[0].text.starts_with('x'));
        assert_eq!(m.take_clipboard_osc52(), None);
    }
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn clipboard_works_the_same_in_a_create_session() {
    let (mut m, target, dir) = create_model("clipboard", "notes.txt");
    type_str(&mut m, "abc");
    press(&mut m, KeyCode::Home);
    press_shift(&mut m, KeyCode::Right);
    press_shift(&mut m, KeyCode::Right);
    press_ctrl(&mut m, KeyCode::Char('c'));
    assert_eq!(m.status.as_deref(), Some("copied 2 chars"));
    assert_eq!(
        m.take_clipboard_osc52().as_deref(),
        Some("\x1b]52;c;YWI=\x07")
    );
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "abc");
    press_ctrl(&mut m, KeyCode::Char('x'));
    assert_eq!(m.status.as_deref(), Some("cut 2 chars"));
    assert_eq!(
        m.take_clipboard_osc52().as_deref(),
        Some("\x1b]52;c;YWI=\x07")
    );
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "c");
    assert!(m.create);
    assert!(
        !target.exists(),
        "clipboard operations never write the file"
    );
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn bracketed_paste_event_text_is_inserted_as_text() {
    let (mut m, path) = temp_model("clippaste", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    m.handle_paste("X\r\nY");
    let edit = m.edit.as_ref().unwrap();
    assert_eq!(edit.lines[0].text, "X");
    assert_eq!(edit.lines[1].text, "Yfn a() {");
    assert!(edit.dirty);
    std::fs::remove_file(&path).expect("temp file is cleaned up");

    // Outside edit mode a paste event changes nothing.
    let mut view = two_root_model();
    let rows_before = view.rows.clone();
    view.handle_paste("ignored");
    assert_eq!(view.rows, rows_before);
    assert!(view.status.is_none());
}

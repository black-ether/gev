use super::*;
use crate::model::RowKind;

// ----- Step 1: Enter entry, edit mode, Esc flows -----

const NESTED_SRC: &str = "fn a() {\n    stmt_a;\n    fn b() {\n        stmt_b;\n        fn c() {\n            stmt_c;\n        }\n    }\n}\n";

#[test]
fn enter_on_title_enters_edit_and_auto_expands() {
    let (mut m, path) = temp_model("title", NESTED_SRC);
    expand(&mut m, &[0]);
    select_section(&mut m, &[0, 0]); // b, collapsed
    press(&mut m, KeyCode::Enter);
    let edit = m.edit.as_ref().expect("Enter on a title enters edit mode");
    assert_eq!(edit.path, vec![0, 0]);
    assert_eq!(edit.orig_range, (3, 8));
    assert_eq!((edit.cursor_line, edit.cursor_col), (0, 0));
    assert!(!edit.dirty);
    // Entry auto-expands the edited section.
    assert!(m.expanded.contains(&vec![0, 0]));
    assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn enter_on_body_line_enters_on_owner_with_cursor_on_that_line() {
    let (mut m, path) = temp_model("body", NESTED_SRC);
    expand(&mut m, &[0]);
    expand(&mut m, &[0, 0]);
    select_body(&mut m, 4); // stmt_b; — owned by b (3..=8)
    press(&mut m, KeyCode::Enter);
    let edit = m.edit.as_ref().expect("Enter on a body line enters edit mode");
    assert_eq!(edit.path, vec![0, 0]);
    assert_eq!(edit.cursor_line, 4 - 3);
    assert_eq!(edit.cursor_col, 0);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn enter_on_file_start_gap_is_noop() {
    let (mut m, path) = temp_model("startgap", "\n\nfn a() {\n    x();\n}\n");
    m.selected = m
        .rows
        .iter()
        .position(|r| r.kind == (RowKind::RootLine { line_no: 1 }))
        .expect("the file-start gap renders root line rows");
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_none());
    assert!(m.status.is_none());
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn enter_without_file_backing_refuses_with_status() {
    // Hand-built models have `raw: None`.
    let mut m = nested_model();
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_none());
    assert_eq!(
        m.status.as_deref(),
        Some("editing unavailable: this view has no file backing")
    );
}

#[test]
fn enter_on_read_only_file_is_refused_and_badges_header() {
    let (mut m, path) = temp_model("readonly", TWO_ROOT_SRC);
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&path, perms).expect("make the temp file read-only");
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_none());
    assert!(m.read_only);
    assert!(
        m.rows[0].text.ends_with("  [read-only]"),
        "header gains the badge: {:?}",
        m.rows[0].text
    );
    assert!(m.status.is_some());
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_readonly(false);
    let _ = std::fs::set_permissions(&path, perms);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn editing_replaces_section_rows_and_suppresses_gap_root_lines() {
    let (mut m, path) = temp_model("render", TWO_ROOT_SRC);
    let (fresh, fresh_path) = temp_model("render-fresh", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_some());
    // The buffer's four rows (a's range + trailing gap)
    // replace a's own rows, in place, right under the
    // header; no RootLine for line 4 remains.
    let edit_rows: Vec<usize> = m
        .rows
        .iter()
        .filter_map(|r| match r.kind {
            RowKind::Edit { index } => Some(index),
            _ => None,
        })
        .collect();
    assert_eq!(edit_rows, vec![0, 1, 2, 3]);
    assert_eq!(m.rows[1].kind, RowKind::Edit { index: 0 });
    assert!(
        m.rows
            .iter()
            .all(|r| !matches!(r.kind, RowKind::RootLine { .. })),
        "root lines inside the buffer range are suppressed"
    );
    // Rows outside the section are unchanged: b's header
    // row reads exactly as in the fresh view model.
    let b_text = |rows: &[Row]| {
        rows.iter()
            .find(|r| matches!(&r.kind, RowKind::Section { head, .. } if *head == vec![1]))
            .expect("b's header row exists")
            .text
            .clone()
    };
    assert_eq!(b_text(&m.rows), b_text(&fresh.rows));
    // The selection sits on the cursor's buffer line.
    assert_eq!(m.rows[m.selected].kind, RowKind::Edit { index: 0 });
    assert_eq!(m.cursor_pos.map(|(_, c)| c), Some(6));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
    std::fs::remove_file(&fresh_path).expect("temp file is cleaned up");
}

#[test]
fn live_renumbering_shifts_section_below_buffer_and_discard_snaps_back() {
    // Step 1.5 Feature 2: TWO_ROOT_SRC — a's buffer is
    // lines 1-4 (range + trailing gap), b starts at 5.
    let (mut m, path) = temp_model("renumber", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    let b_text = |m: &Model| {
        m.rows
            .iter()
            .find(|r| matches!(&r.kind, RowKind::Section { head, .. } if *head == vec![1]))
            .expect("b's header row exists")
            .text
            .clone()
    };
    assert_eq!(b_text(&m), "5 ▶ | fn b() {");
    // Split a buffer line: delta +1, b displays 6 —
    // while its stored start stays 5 pre-save.
    press(&mut m, KeyCode::Enter);
    assert_eq!(m.edit.as_ref().unwrap().delta(), 1);
    assert_eq!(b_text(&m), "6 ▶ | fn b() {");
    assert_eq!(m.outline.sections[1].start_line, 5);
    // Join buffer lines back (Backspace at a line
    // start undoes the split; a second join on the
    // next line takes the delta to −1): b displays 4.
    press(&mut m, KeyCode::Backspace);
    assert_eq!(m.edit.as_ref().unwrap().delta(), 0);
    press(&mut m, KeyCode::Down);
    press(&mut m, KeyCode::Backspace);
    assert_eq!(m.edit.as_ref().unwrap().delta(), -1);
    assert_eq!(b_text(&m), "4 ▶ | fn b() {");
    // Esc + y discards: numbers snap back to the
    // originals and nothing reached disk.
    press(&mut m, KeyCode::Esc);
    press(&mut m, KeyCode::Char('y'));
    assert!(m.edit.is_none());
    assert_eq!(b_text(&m), "5 ▶ | fn b() {");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn clean_esc_exits_edit_immediately() {
    let (mut m, path) = temp_model("cleanesc", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_some());
    press(&mut m, KeyCode::Esc);
    assert!(m.edit.is_none());
    assert!(m.status.is_none());
    assert!(m.cursor_pos.is_none());
    // The selection lands on the edited section's header.
    assert_eq!(selected_section_head(&m), Some(vec![0]));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn dirty_esc_asks_n_keeps_editing_y_discards() {
    let (mut m, path) = temp_model("dirtyesc", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('x'));
    let edit = m.edit.as_ref().unwrap();
    assert!(edit.dirty);
    assert!(edit.lines[0].text.starts_with('x'));
    // Esc on a dirty buffer asks instead of exiting.
    press(&mut m, KeyCode::Esc);
    assert!(m.edit.is_some());
    assert_eq!(
        m.edit.as_ref().unwrap().pending,
        Some(crate::edit::Pending::Discard)
    );
    assert!(m.status.as_deref().is_some_and(|s| s.contains("Discard")));
    // `n` returns to editing with the buffer intact.
    press(&mut m, KeyCode::Char('n'));
    let edit = m.edit.as_ref().expect("n keeps editing");
    assert_eq!(edit.pending, None);
    assert!(edit.lines[0].text.starts_with('x'));
    assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
    // Esc again, then `y` discards and exits.
    press(&mut m, KeyCode::Esc);
    press(&mut m, KeyCode::Char('y'));
    assert!(m.edit.is_none());
    assert!(m.status.is_none());
    assert_eq!(selected_section_head(&m), Some(vec![0]));
    // Nothing is ever written in this stage.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn ctrl_s_with_no_edits_round_trips_crlf_bytes_exactly() {
    let src = "fn a() {\r\n    x();\r\n}\r\n\r\nfn b() {\r\n    y();\r\n}\r\n";
    let (mut m, path) = temp_model("roundtrip", src);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_some());
    press_ctrl_s(&mut m);
    assert_eq!(std::fs::read(&path).unwrap(), src.as_bytes());
    assert!(m.edit.is_some(), "save-and-stay: still editing");
    assert_eq!(m.status.as_deref(), Some("saved"));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn ctrl_s_preserves_each_lines_own_ending_policy_b() {
    // CRLF file with one LF line (line 2) inside the
    // edited section. Editing that line keeps its LF;
    // a line created by splitting it takes the file's
    // dominant ending (CRLF).
    let src = "fn a() {\r\n    x();\n}\r\n";
    let (mut m, path) = temp_model("policyb", src);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Down); // onto the LF line
    press(&mut m, KeyCode::Char('Z')); // edit its text
    press(&mut m, KeyCode::Enter); // split it: tail is a new line
    press_ctrl_s(&mut m);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"fn a() {\r\nZ\n    x();\r\n}\r\n"
    );
    assert!(m.edit.is_some());
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn save_and_stay_clears_dirty_and_a_second_save_lands() {
    let (mut m, path) = temp_model("stay", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('x'));
    press_ctrl_s(&mut m);
    let edit = m.edit.as_ref().expect("still editing after save");
    assert_eq!(edit.path, vec![0]);
    assert!(!edit.dirty, "dirty cleared by the fresh buffer");
    assert_eq!(m.status.as_deref(), Some("saved"));
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .starts_with("xfn a() {"));
    // The guard baseline moved to the saved hash: a
    // second immediate save succeeds (it does not
    // refuse), and its edits land too. The fresh
    // buffer's cursor is at (0,0), so `y` lands first.
    press(&mut m, KeyCode::Char('y'));
    press_ctrl_s(&mut m);
    assert!(m.edit.is_some());
    assert_eq!(m.status.as_deref(), Some("saved"));
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .starts_with("yxfn a() {"));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn save_with_more_lines_shifts_following_sections() {
    let (mut m, path) = temp_model("grow", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    // Split the first line at its start: the buffer
    // gains a line above everything in the section.
    press(&mut m, KeyCode::Enter);
    press_ctrl_s(&mut m);
    assert!(m.edit.is_some(), "still editing the same section");
    assert_eq!(m.edit.as_ref().unwrap().path, vec![0]);
    // b moved from line 5 to line 6, on disk and in
    // the re-parsed outline.
    let disk = std::fs::read_to_string(&path).unwrap();
    assert_eq!(disk.lines().count(), 8);
    assert_eq!(m.outline.sections[1].start_line, 6);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn hash_guard_refuses_then_n_keeps_editing_y_reloads() {
    let (mut m, path) = temp_model("guard", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('x'));
    // The file changes on disk mid-edit.
    let external = "fn ext() {\n    z();\n}\n";
    std::fs::write(&path, external).expect("external rewrite");
    press_ctrl_s(&mut m);
    assert_eq!(
        m.edit.as_ref().unwrap().pending,
        Some(crate::edit::Pending::Reload)
    );
    assert!(m.status.as_deref().is_some_and(|s| s.contains("changed on disk")));
    // The buffer was NOT written over the external change.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), external);
    // `n` keeps editing, buffer intact.
    press(&mut m, KeyCode::Char('n'));
    let edit = m.edit.as_ref().expect("n keeps editing");
    assert_eq!(edit.pending, None);
    assert!(edit.lines[0].text.starts_with('x'));
    assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
    // Saving again prompts again (the guard baseline
    // did not move).
    press_ctrl_s(&mut m);
    assert_eq!(
        m.edit.as_ref().unwrap().pending,
        Some(crate::edit::Pending::Reload)
    );
    // `y` reloads: edit closed, model shows the
    // external content.
    press(&mut m, KeyCode::Char('y'));
    assert!(m.edit.is_none());
    assert_eq!(
        m.status.as_deref(),
        Some("reloaded from disk — edits discarded")
    );
    assert!(m.lines.iter().any(|l| l == "fn ext() {"));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn save_of_a_vanishing_section_saves_but_closes_edit() {
    let src = "fn only() {\n    x();\n}\n";
    let (mut m, path) = temp_model("vanish", src);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    // Delete every line's text. (Deleting only the
    // declaration is NOT enough: the fallback producer
    // turns the orphaned body lines into `code`
    // sections, and path [0] would resolve to one of
    // them — verified against the real producer.) A
    // blank file has no sections at all, so the edited
    // section's index-path cannot resolve.
    for (i, len) in ["fn only() {".len(), "    x();".len(), "}".len()]
        .into_iter()
        .enumerate()
    {
        if i > 0 {
            press(&mut m, KeyCode::Down);
        }
        for _ in 0..len {
            press(&mut m, KeyCode::Delete);
        }
    }
    press_ctrl_s(&mut m);
    // The file IS saved with the new content…
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "\n\n\n");
    // …but edit mode closed, with the notice.
    assert!(m.edit.is_none());
    assert!(m
        .status
        .as_deref()
        .is_some_and(|s| s.starts_with("saved") && s.contains("no longer exists")));
    assert!(m.selected < m.rows.len());
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

fn edit_first_line(m: &Model) -> String {
    m.edit.as_ref().expect("in edit mode").lines[0].text.clone()
}

#[test]
fn ctrl_z_undoes_a_typing_burst_and_redo_reapplies_it() {
    let (mut m, path) = temp_model("undoburst", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    type_str(&mut m, "xyz");
    assert_eq!(edit_first_line(&m), "xyzfn a() {");
    assert!(m.edit.as_ref().unwrap().dirty);
    // The whole burst is ONE unit (coalescing).
    press_ctrl_z(&mut m);
    assert_eq!(edit_first_line(&m), "fn a() {");
    assert_eq!(m.status.as_deref(), Some("undone"));
    assert!(
        !m.edit.as_ref().unwrap().dirty,
        "undo back to the entry content is clean"
    );
    // Nothing was ever saved: the disk never moved.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    press_ctrl_z(&mut m);
    assert_eq!(m.status.as_deref(), Some("nothing to undo"));
    // Redo via Ctrl+Shift+Z (the Char('Z') + CONTROL
    // shape), then undo and redo via Ctrl+Y.
    let quit = m.handle_key(KeyEvent::new(
        KeyCode::Char('Z'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ));
    assert!(!quit);
    assert_eq!(edit_first_line(&m), "xyzfn a() {");
    assert_eq!(m.status.as_deref(), Some("redone"));
    press_ctrl_z(&mut m);
    press_ctrl(&mut m, KeyCode::Char('y'));
    assert_eq!(edit_first_line(&m), "xyzfn a() {");
    assert_eq!(m.status.as_deref(), Some("redone"));
    // Still nothing written: redo in an unsaved session
    // is a buffer step, never a write.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn undo_after_save_restores_the_prior_file_bytes_and_redo_rewrites_them() {
    let (mut m, path) = temp_model("undocross", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('x'));
    press_ctrl_s(&mut m);
    assert_eq!(m.status.as_deref(), Some("saved"));
    let saved = std::fs::read(&path).unwrap();
    assert!(saved.starts_with(b"xfn a() {"));
    assert!(m.edit.is_some(), "save-and-stay keeps editing");
    // Ctrl+Z now undoes THE SAVE: the pre-save content
    // goes back through the guarded save path, and the
    // file on disk returns to its prior bytes exactly.
    press_ctrl_z(&mut m);
    assert_eq!(m.status.as_deref(), Some("undone — saved"));
    assert_eq!(std::fs::read(&path).unwrap(), TWO_ROOT_SRC.as_bytes());
    let edit = m.edit.as_ref().expect("still editing after the crossing undo");
    assert!(!edit.dirty, "buffer and disk agree again");
    assert_eq!(edit.lines[0].text, "fn a() {");
    // Redo re-applies the save the same way.
    press_ctrl(&mut m, KeyCode::Char('y'));
    assert_eq!(m.status.as_deref(), Some("redone — saved"));
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    assert!(!m.edit.as_ref().unwrap().dirty);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn undo_of_a_save_refuses_when_the_file_changed_externally() {
    let (mut m, path) = temp_model("undoguard", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('x'));
    press_ctrl_s(&mut m);
    assert_eq!(m.status.as_deref(), Some("saved"));
    // Someone else rewrites the file after the save.
    let external = "fn ext() {\n    z();\n}\n";
    std::fs::write(&path, external).expect("external rewrite");
    // The crossing undo runs into the hash guard: it
    // refuses, offers the reload, and force-writes
    // nothing — the external bytes survive untouched.
    press_ctrl_z(&mut m);
    assert_eq!(
        m.edit.as_ref().unwrap().pending,
        Some(crate::edit::Pending::Reload)
    );
    assert!(m.status.as_deref().is_some_and(|s| s.contains("changed on disk")));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), external);
    // `n` keeps editing: the buffer holds the restored
    // pre-save text, dirty against the saved state.
    press(&mut m, KeyCode::Char('n'));
    let edit = m.edit.as_ref().expect("n keeps editing");
    assert_eq!(edit.pending, None);
    assert_eq!(edit.lines[0].text, "fn a() {");
    assert!(edit.dirty);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn undo_within_the_buffer_after_a_save_does_not_write() {
    let (mut m, path) = temp_model("undoinner", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('x'));
    press_ctrl_s(&mut m);
    let saved = std::fs::read(&path).unwrap();
    // A post-save edit, then its undo: both are buffer
    // steps around the saved state — the disk must not
    // move, and landing back on the saved content is
    // clean (no crossing, no write).
    press(&mut m, KeyCode::Char('y'));
    assert!(m.edit.as_ref().unwrap().dirty);
    press_ctrl_z(&mut m);
    assert_eq!(m.status.as_deref(), Some("undone"));
    assert!(!m.edit.as_ref().unwrap().dirty);
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn paste_is_one_undo_unit() {
    let (mut m, path) = temp_model("undopaste", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    m.handle_paste("hello\nworld");
    let edit = m.edit.as_ref().unwrap();
    assert_eq!(edit.lines[0].text, "hello");
    assert_eq!(edit.lines[1].text, "worldfn a() {");
    // One Ctrl+Z takes the whole paste back.
    press_ctrl_z(&mut m);
    assert_eq!(edit_first_line(&m), "fn a() {");
    assert!(!m.edit.as_ref().unwrap().dirty);
    press_ctrl_z(&mut m);
    assert_eq!(m.status.as_deref(), Some("nothing to undo"));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn esc_after_undo_back_to_clean_exits_without_asking() {
    let (mut m, path) = temp_model("undoesc", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('x'));
    press_ctrl_z(&mut m);
    // The buffer is clean again, so Esc is the plain
    // exit — no discard confirmation is armed.
    let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!quit, "leaving edit mode does not quit the viewer");
    assert!(m.edit.is_none(), "Esc exited at once: the buffer was clean");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TWO_ROOT_SRC);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

/// The exact bytes a create session's first save
/// writes for the given line texts: each line
/// terminated with the platform's default new-file
/// ending (`rawfile::default_new_file_ending` — CRLF
/// on Windows, LF elsewhere), no BOM. The first-save
/// byte/hash expectations are built from this so they
/// state the platform's deliberate behavior instead
/// of assuming LF.
fn default_ended_bytes(lines: &[&str]) -> Vec<u8> {
    let ending = crate::rawfile::default_new_file_ending().bytes();
    let mut out = Vec::new();
    for line in lines {
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(ending);
    }
    out
}

#[test]
fn create_session_opens_in_edit_mode_on_an_empty_buffer_with_badge() {
    let (m, target, dir) = create_model("initial", "draft.rs");
    assert!(m.create);
    assert_eq!(m.path, target.to_string_lossy());
    // Header: the target path as given, plus the badge.
    assert_eq!(
        m.rows[0].text,
        format!("{}  [new file]", target.to_string_lossy())
    );
    assert_eq!(m.rows[0].kind, RowKind::FileHeader);
    // No outline: no sections, no nodes — the whole
    // future file is the buffer.
    assert!(m.outline.sections.is_empty());
    assert!(m.nodes.is_empty());
    // Edit mode is active from the start, on one empty
    // line, cursor at the top, not dirty.
    let edit = m.edit.as_ref().expect("create session opens in edit mode");
    assert_eq!(edit.lines.len(), 1);
    assert_eq!(edit.lines[0].text, "");
    assert_eq!(edit.lines[0].ending, crate::rawfile::Ending::None);
    assert_eq!((edit.cursor_line, edit.cursor_col), (0, 0));
    assert!(!edit.dirty);
    // Synthesised byte defaults: no BOM, and new lines
    // take the OS-conventional ending.
    assert_eq!(edit.dominant, Some(crate::rawfile::default_new_file_ending()));
    let raw = m.raw.as_ref().expect("synthesised raw facts");
    assert!(!raw.bom);
    // Rows: header + the one buffer line; the selection
    // and terminal cursor sit on the buffer line.
    assert_eq!(m.rows.len(), 2);
    assert_eq!(m.rows[1].kind, RowKind::Edit { index: 0 });
    assert_eq!(m.rows[1].text, "1   | ");
    assert_eq!(m.selected, 1);
    assert_eq!(m.cursor_pos.map(|(r, _)| r), Some(1));
    assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
    // Merely opening the session wrote nothing.
    assert!(!target.exists());
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn create_session_editing_mechanics() {
    let (mut m, target, dir) = create_model("mechanics", "notes.txt");
    // Typing, Enter split, Backspace join: the ordinary
    // Step 1 mechanics, over the whole-file buffer.
    type_str(&mut m, "ab");
    press(&mut m, KeyCode::Enter);
    type_str(&mut m, "cd");
    let edit = m.edit.as_ref().unwrap();
    assert!(edit.dirty);
    assert_eq!(
        edit.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
        vec!["ab", "cd"]
    );
    // The split line took the synthesised dominant
    // (OS-conventional) ending; the last line is still
    // unterminated.
    assert_eq!(
        edit.lines[0].ending,
        crate::rawfile::default_new_file_ending()
    );
    assert_eq!(edit.lines[1].ending, crate::rawfile::Ending::None);
    assert_eq!(m.rows.len(), 3, "header + two buffer rows");
    assert!(!target.exists(), "nothing is written before the first save");
    // Backspace at a line start joins back to one line.
    press(&mut m, KeyCode::Home);
    press(&mut m, KeyCode::Backspace);
    let edit = m.edit.as_ref().unwrap();
    assert_eq!(edit.lines.len(), 1);
    assert_eq!(edit.lines[0].text, "abcd");
    assert!(!target.exists());
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn create_session_rs_buffer_highlights_live_but_txt_stays_plain() {
    use crate::highlight::Group;
    // `.rs`: detection (the loader pipeline's, from the
    // path) yields rust, and the live provider colours
    // the buffer from the first edits.
    let (mut m, _target, dir) = create_model("hl-rs", "code.rs");
    assert_eq!(m.outline.lang, "rust");
    type_str(&mut m, "fn a() {}");
    std::thread::sleep(crate::edit::REHIGHLIGHT_DEBOUNCE + Duration::from_millis(25));
    m.refresh_rehighlight_if_due();
    let row = m
        .rows
        .iter()
        .find(|r| r.kind == (RowKind::Edit { index: 0 }))
        .expect("buffer row exists");
    assert!(
        row.spans.iter().any(|&(_, _, g)| g == Group::Keyword),
        "rust buffer is highlighted live: {:?}",
        row.spans
    );
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
    // `.txt`: detection yields text — no grammar, so the
    // buffer stays plain but fully editable.
    let (mut m, _target, dir) = create_model("hl-txt", "notes.txt");
    assert_eq!(m.outline.lang, "text");
    type_str(&mut m, "fn a() {}");
    std::thread::sleep(crate::edit::REHIGHLIGHT_DEBOUNCE + Duration::from_millis(25));
    m.refresh_rehighlight_if_due();
    let row = m
        .rows
        .iter()
        .find(|r| r.kind == (RowKind::Edit { index: 0 }))
        .expect("buffer row exists");
    assert!(row.spans.is_empty(), "text buffer renders plain");
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "fn a() {}");
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn create_session_ps1_buffer_has_no_live_provider() {
    // A `.ps1` create session: detection yields
    // powershell, a fallback language — no live provider
    // is constructed, and the typed buffer renders its
    // at-open spans (none: the file does not exist yet)
    // until the first save re-reads it as a real file.
    let (mut m, _target, dir) = create_model("hl-ps1", "script.ps1");
    assert_eq!(m.outline.lang, "powershell");
    assert!(m.live.is_none());
    type_str(&mut m, "Write-Output \"hi\"");
    std::thread::sleep(crate::edit::REHIGHLIGHT_DEBOUNCE + Duration::from_millis(25));
    m.refresh_rehighlight_if_due();
    assert!(m.live.is_none());
    let row = m
        .rows
        .iter()
        .find(|r| r.kind == (RowKind::Edit { index: 0 }))
        .expect("buffer row exists");
    assert!(row.spans.is_empty(), "ps1 create buffer renders plain until save");
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "Write-Output \"hi\"");
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn create_session_extensionless_path_is_plain_and_editable() {
    let (mut m, target, dir) = create_model("noext", "notes");
    assert_eq!(m.outline.lang, "unknown");
    type_str(&mut m, "hello");
    assert_eq!(m.edit.as_ref().unwrap().lines[0].text, "hello");
    assert!(!target.exists());
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn create_session_discard_leaves_no_file_on_disk() {
    let (mut m, target, dir) = create_model("discard", "gone.rs");
    type_str(&mut m, "fn never_saved() {}");
    assert!(m.edit.as_ref().unwrap().dirty);
    // Esc asks first (and does not quit); `n` keeps
    // editing; Esc + `y` discards — which ends the
    // session (there is no view to return to).
    let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!quit);
    assert_eq!(
        m.edit.as_ref().unwrap().pending,
        Some(crate::edit::Pending::Discard)
    );
    let quit = m.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
    assert!(!quit);
    assert!(m.edit.is_some(), "`n` keeps editing");
    let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!quit);
    let quit = m.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    assert!(quit, "discarding a create session ends it");
    assert!(m.edit.is_none());
    assert!(!target.exists(), "discard leaves no file on disk");
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn create_session_clean_esc_ends_it_and_leaves_no_file() {
    let (mut m, target, dir) = create_model("cleanesc", "empty.md");
    assert!(!m.edit.as_ref().unwrap().dirty);
    let quit = m.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(quit, "a clean create buffer's Esc ends the session");
    assert!(m.edit.is_none());
    assert!(!target.exists());
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

// ----- Step 2 Stage 2: the first save -----

#[test]
fn first_save_writes_exact_bytes_and_lands_in_view_mode_on_the_outline() {
    let (mut m, target, dir) = create_model("firstsave", "draft.rs");
    // Typed with Enter splits: the final Enter is the
    // file's final newline, as typed.
    type_text(&mut m, "fn a() {\n    x();\n}\n");
    assert!(m.edit.as_ref().unwrap().dirty);
    press_ctrl_s(&mut m);
    // The file exists with exactly the typed bytes:
    // every line terminated with the platform's
    // default new-file ending, no BOM.
    let expected = default_ended_bytes(&["fn a() {", "    x();", "}"]);
    assert_eq!(std::fs::read(&target).unwrap(), expected);
    // The session transitioned to an ordinary view
    // session: no create state, no edit buffer, no
    // `[new file]` badge, `created` status.
    assert!(!m.create);
    assert!(m.edit.is_none());
    assert!(m.live.is_none());
    assert!(m.cursor_pos.is_none());
    assert_eq!(m.status.as_deref(), Some("created"));
    assert!(
        !m.rows[0].text.contains("[new file]"),
        "badge is gone after the first save: {:?}",
        m.rows[0].text
    );
    // Landed on the parsed outline of the new file,
    // selection where a normal open puts it.
    assert_eq!(m.outline.sections.len(), 1);
    assert_eq!(m.lines, vec!["fn a() {", "    x();", "}"]);
    assert_eq!(m.selected, 1);
    assert_eq!(selected_section_head(&m), Some(vec![0]));
    // The raw baseline is real now: its hash is the
    // written bytes' hash.
    let raw = m.raw.as_ref().expect("real raw facts after first save");
    assert_eq!(raw.hash, rrg::rules::fnv1a_hex(&expected));
    assert!(!raw.bom);
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn first_save_guard_refuses_when_the_target_appeared_then_dismiss_or_abandon() {
    let (mut m, target, dir) = create_model("guard2", "draft.rs");
    type_str(&mut m, "fn mine() {}");
    // Another process creates the target meanwhile.
    let external = "fn ext() {\n    z();\n}\n";
    std::fs::write(&target, external).expect("external creation");
    press_ctrl_s(&mut m);
    // Refused: nothing written, buffer intact, the
    // reload-style offer is pending.
    assert_eq!(
        m.edit.as_ref().unwrap().pending,
        Some(crate::edit::Pending::Reload)
    );
    assert!(m
        .status
        .as_deref()
        .is_some_and(|s| s.contains("now exists on disk")));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), external);
    assert!(m.create);
    // Dismiss (`n`): keeps editing the unsaved buffer.
    press(&mut m, KeyCode::Char('n'));
    let edit = m.edit.as_ref().expect("dismiss keeps editing");
    assert_eq!(edit.pending, None);
    assert_eq!(edit.lines[0].text, "fn mine() {}");
    assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
    assert!(m.create);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), external);
    // Saving again refuses again; `y` abandons the
    // create buffer and opens the existing file as an
    // ordinary view session.
    press_ctrl_s(&mut m);
    assert_eq!(
        m.edit.as_ref().unwrap().pending,
        Some(crate::edit::Pending::Reload)
    );
    press(&mut m, KeyCode::Char('y'));
    assert!(m.edit.is_none());
    assert!(!m.create, "abandon lands in a normal view session");
    assert_eq!(
        m.status.as_deref(),
        Some("opened the existing file — create buffer discarded")
    );
    assert!(m.lines.iter().any(|l| l == "fn ext() {"));
    assert!(!m.rows[0].text.contains("[new file]"));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), external);
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn first_save_with_a_missing_parent_fails_naming_the_directory() {
    // `new nope/x.rs`: the parent `nope` never exists.
    let dir = std::env::temp_dir().join(format!(
        "gev-step2-missingparent-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir creates");
    let target = dir.join("nope").join("x.rs");
    let display = target.to_string_lossy().into_owned();
    let mut m = Model::create_session(display, LoadedTheme::built_in(), false);
    type_str(&mut m, "hello");
    press_ctrl_s(&mut m);
    // Failure status names the missing directory; no
    // file, no auto-mkdir, buffer intact, still a
    // create session in edit mode.
    let status = m.status.clone().expect("a failure status is shown");
    assert!(
        status.contains("parent directory does not exist") && status.contains("nope"),
        "status names the missing directory: {status}"
    );
    assert!(!target.exists());
    assert!(!dir.join("nope").exists(), "no directory is created");
    assert!(m.create);
    let edit = m.edit.as_ref().expect("still editing after the failure");
    assert_eq!(edit.lines[0].text, "hello");
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn after_the_first_save_the_session_is_an_ordinary_edit_session() {
    let (mut m, target, dir) = create_model("ordinary", "code.rs");
    type_text(&mut m, "fn a() {\n    x();\n}\n");
    press_ctrl_s(&mut m);
    assert_eq!(m.status.as_deref(), Some("created"));
    assert!(m.edit.is_none());
    // Enter the section, edit, Ctrl+S: Step 1's
    // save-and-stay, byte for byte.
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_some(), "Enter enters the new file's section");
    press(&mut m, KeyCode::Char('y'));
    press_ctrl_s(&mut m);
    assert!(m.edit.is_some(), "save-and-stay after the transition");
    assert_eq!(m.status.as_deref(), Some("saved"));
    assert_eq!(
        std::fs::read(&target).unwrap(),
        default_ended_bytes(&["yfn a() {", "    x();", "}"])
    );
    // And the hash guard guards it like any opened
    // file: an external change refuses the next save.
    std::fs::write(&target, "fn ext() {}\n").expect("external rewrite");
    press(&mut m, KeyCode::Char('z'));
    press_ctrl_s(&mut m);
    assert_eq!(
        m.edit.as_ref().unwrap().pending,
        Some(crate::edit::Pending::Reload)
    );
    assert!(m
        .status
        .as_deref()
        .is_some_and(|s| s.contains("changed on disk")));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "fn ext() {}\n");
    press(&mut m, KeyCode::Char('n'));
    assert!(m.edit.is_some());
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn first_save_of_an_untouched_empty_buffer_creates_an_empty_file() {
    let (mut m, target, dir) = create_model("empty", "empty.rs");
    assert!(!m.edit.as_ref().unwrap().dirty, "the buffer is untouched");
    // A non-dirty buffer still saves: the file is created.
    press_ctrl_s(&mut m);
    assert!(target.exists());
    assert_eq!(std::fs::read(&target).unwrap(), b"");
    assert!(!m.create);
    assert!(m.edit.is_none());
    assert_eq!(m.status.as_deref(), Some("created"));
    assert!(m.selected < m.rows.len());
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn first_save_write_failure_keeps_the_buffer_and_create_state() {
    // The target's parent exists but is a regular
    // file, so the write itself fails (ENOTDIR) even
    // though the parent check passes.
    let dir =
        std::env::temp_dir().join(format!("gev-step2-writefail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir creates");
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, "not a directory").expect("blocker file writes");
    let target = blocker.join("x.rs");
    let display = target.to_string_lossy().into_owned();
    let mut m = Model::create_session(display, LoadedTheme::built_in(), false);
    type_str(&mut m, "hi");
    press_ctrl_s(&mut m);
    assert!(
        m.status
            .as_deref()
            .is_some_and(|s| s.starts_with("save failed:")),
        "the write failure surfaces as a status: {:?}",
        m.status
    );
    assert!(m.create);
    let edit = m.edit.as_ref().expect("still editing after the failure");
    assert_eq!(edit.lines[0].text, "hi");
    assert_eq!(
        std::fs::read_to_string(&blocker).unwrap(),
        "not a directory"
    );
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

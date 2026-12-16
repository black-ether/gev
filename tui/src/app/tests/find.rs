use super::*;
use crate::model::RowKind;
use crate::outline::finish;
use rrg::model::{Section, Stats, Tier};

// ------------------------------------------------
// Find (see `crate::find`).
// ------------------------------------------------

const FIND_SRC: &str = "fn alpha() {\n    needle_one();\n    if true {\n        needle_two();\n    }\n}\n\nfn beta() {\n    needle_three();\n    NeedleCase();\n}\n";

/// Type a query into the open bar, key by key.
fn bar_type(m: &mut Model, query: &str) {
    for c in query.chars() {
        press(m, KeyCode::Char(c));
    }
}

#[test]
fn find_bar_opens_types_and_lands_on_the_first_match() {
    let (mut m, path) = temp_model("findopen", FIND_SRC);
    press(&mut m, KeyCode::Char('/'));
    assert!(m.search.bar_open, "the bar opens on /");
    bar_type(&mut m, "needle");
    // Smart-case: the all-lowercase query also matches
    // `NeedleCase` — four matches, in source order.
    assert_eq!(m.search.matches.len(), 4);
    assert_eq!(m.search.current, Some(0));
    assert_eq!(m.search.counter(false), "1/4");
    // The first match (line 2) is landed on: alpha was
    // expanded and the selection is its body row.
    assert!(m.expanded.contains(&vec![0]), "alpha expanded");
    let row = &m.rows[m.selected];
    assert!(
        matches!(&row.kind, RowKind::Body { line_no: 2, .. }),
        "landed on line 2: {:?}",
        row.kind
    );
    // The landed row carries the current-match span.
    assert!(
        row.search.iter().any(|&(_, _, current)| current),
        "current span on the row: {:?}",
        row.search
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn find_smart_case_uppercase_query_is_case_sensitive() {
    let (mut m, path) = temp_model("findcase", FIND_SRC);
    press(&mut m, KeyCode::Char('/'));
    bar_type(&mut m, "Needle");
    // Only `NeedleCase();` (line 10) matches exactly.
    assert_eq!(m.search.matches.len(), 1);
    assert_eq!(m.search.matches[0].line, 9);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn find_esc_keeps_the_search_and_n_and_n_cycle_with_wrap() {
    let (mut m, path) = temp_model("findcycle", FIND_SRC);
    press(&mut m, KeyCode::Char('/'));
    bar_type(&mut m, "needle");
    press(&mut m, KeyCode::Esc);
    assert!(!m.search.bar_open, "Esc closes the bar");
    assert_eq!(m.search.matches.len(), 4, "the search survives Esc");
    assert_eq!(m.status.as_deref(), Some("find: 1/4"));
    press(&mut m, KeyCode::Char('n'));
    assert_eq!(m.search.current, Some(1));
    assert_eq!(m.status.as_deref(), Some("find: 2/4"));
    assert!(
        matches!(&m.rows[m.selected].kind, RowKind::Body { line_no: 4, .. }),
        "second match is line 4"
    );
    press(&mut m, KeyCode::Char('n'));
    press(&mut m, KeyCode::Char('n'));
    assert_eq!(m.search.current, Some(3), "fourth match");
    press(&mut m, KeyCode::Char('n'));
    assert_eq!(m.search.current, Some(0), "n wraps to the first");
    press(&mut m, KeyCode::Char('N'));
    assert_eq!(m.search.current, Some(3), "N wraps back to the last");
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn find_jump_expands_ancestors_and_the_containing_section() {
    let (mut m, path) = temp_model("findexpand", FIND_SRC);
    press(&mut m, KeyCode::Char('/'));
    bar_type(&mut m, "needle_two");
    assert_eq!(m.search.matches.len(), 1);
    // Line 4 lives in the `if` inside `alpha`: both
    // are expanded, and the selection is the body row.
    assert!(m.expanded.contains(&vec![0]), "alpha expanded: {:?}", m.expanded);
    assert!(
        m.expanded.iter().any(|p| p.len() == 2),
        "the if section expanded too: {:?}",
        m.expanded
    );
    assert!(
        matches!(&m.rows[m.selected].kind, RowKind::Body { line_no: 4, .. }),
        "landed on line 4: {:?}",
        m.rows[m.selected].kind
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn find_folded_sections_tally_their_hidden_matches() {
    let (mut m, path) = temp_model("findtally", FIND_SRC);
    // A live search, nothing expanded, no jump: the
    // collapsed sections tally their hidden matches.
    m.search.query = "needle".to_string();
    m.recompute_view_matches((0, 0));
    m.rebuild();
    let header_of = |m: &Model, head: &[usize]| {
        m.rows
            .iter()
            .find(|r| matches!(&r.kind, RowKind::Section { head: h, .. } if h.as_slice() == head))
            .map(|r| r.text.clone())
            .expect("section row exists")
    };
    assert!(
        header_of(&m, &[0]).contains("·2"),
        "alpha hides the matches on lines 2 and 4: {:?}",
        header_of(&m, &[0])
    );
    assert!(
        header_of(&m, &[1]).contains("·2"),
        "beta hides lines 9 and 10: {:?}",
        header_of(&m, &[1])
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn find_compact_reveal_lands_a_root_gap_match_visibly() {
    // A hand-built model whose line 4 is a root gap
    // line carrying the needle.
    let src = "fn a() {\n    x();\n}\n// needle at root\nfn b() {\n    y();\n}\n";
    let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
    let sections = vec![
        Section::new("fn", "fn a() {", 1, 3),
        Section::new("fn", "fn b() {", 5, 7),
    ];
    let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
    let outline = FileOutline {
        path: "gap.rs".to_string(),
        lang: "rust".to_string(),
        total_lines: lines.len(),
        tier: Tier::Generic,
        hash: String::new(),
        sections,
        stats,
        fallback_reason: None,
        lang_unknown: false,
    };
    let mut m = Model::new(finish(outline, lines));
    m.compact = true;
    m.rebuild();
    assert!(
        !m.rows
            .iter()
            .any(|r| r.kind == (RowKind::RootLine { line_no: 4 })),
        "compact hides the gap line before the search"
    );
    press(&mut m, KeyCode::Char('/'));
    bar_type(&mut m, "needle");
    assert_eq!(m.search.matches.len(), 1);
    // The reveal exception: the gap line renders
    // despite compact, and the selection lands on it.
    let row = &m.rows[m.selected];
    assert_eq!(row.kind, RowKind::RootLine { line_no: 4 });
    assert!(
        row.search.iter().any(|&(_, _, current)| current),
        "the revealed row carries the current span"
    );
}

#[test]
fn find_no_matches_counter_and_status() {
    let (mut m, path) = temp_model("findnone", FIND_SRC);
    press(&mut m, KeyCode::Char('/'));
    bar_type(&mut m, "zzz");
    assert!(m.search.matches.is_empty());
    assert_eq!(m.search.counter(false), "no matches");
    press(&mut m, KeyCode::Esc);
    assert_eq!(m.status.as_deref(), Some("find: no matches"));
    press(&mut m, KeyCode::Char('n'));
    assert_eq!(m.status.as_deref(), Some("find: no matches"));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn find_clear_button_semantics_close_find_bar_clear() {
    let (mut m, path) = temp_model("findclear", FIND_SRC);
    press(&mut m, KeyCode::Char('/'));
    bar_type(&mut m, "needle");
    assert_eq!(m.search.matches.len(), 4);
    // The ✕ path (close_find_bar with clear): the
    // search is gone entirely — no query, no matches,
    // no overlay spans on any row.
    m.close_find_bar(true);
    assert!(!m.search.bar_open);
    assert!(m.search.query.is_empty());
    assert!(m.search.matches.is_empty());
    assert!(m.rows.iter().all(|r| r.search.is_empty()));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn find_bar_buttons_have_hit_regions() {
    let (mut m, path) = temp_model("findhits", FIND_SRC);
    set_viewport_framed(&mut m, 80, 24, 0);
    press(&mut m, KeyCode::Char('/'));
    bar_type(&mut m, "needle");
    let layout = m.bar_layout(78);
    assert_eq!(layout.hits.len(), 3, "three buttons");
    // Every hit range's midpoint maps back to its
    // button through the terminal geometry.
    for (button, start, end) in &layout.hits {
        let col = (start + end - 1) / 2;
        let got = m.bar_button_at(1 + col as u16, 1);
        assert_eq!(got, Some(*button), "button at bar col {col}");
    }
    // The content rows below are not buttons.
    assert_eq!(m.bar_button_at(10, 5), None);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn find_in_edit_mode_searches_only_the_section_and_selects() {
    let (mut m, path) = temp_model("findedit", FIND_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_some(), "editing alpha");
    press_ctrl(&mut m, KeyCode::Char('f'));
    assert!(m.search.bar_open, "Ctrl+F opens the bar in edit mode");
    bar_type(&mut m, "needle");
    // The buffer is alpha only: beta's two matches are
    // out of scope.
    assert_eq!(m.search.edit_matches.len(), 2);
    assert_eq!(m.search.edit_current, Some(0));
    assert_eq!(m.search.counter(true), "1/2");
    // The match is selected: the cursor sits at its
    // end, the selection spans exactly `needle`.
    let edit = m.edit.as_ref().expect("still editing");
    assert_eq!(
        (edit.cursor_line, edit.cursor_col),
        (1, 10),
        "cursor at the match end"
    );
    assert_eq!(edit.selection_range(), Some(((1, 4), (1, 10))));
    // ↓ cycles within the section; Esc then leaves the
    // cursor on the current match, still editing.
    press(&mut m, KeyCode::Down);
    assert_eq!(m.search.edit_current, Some(1));
    press(&mut m, KeyCode::Esc);
    assert!(!m.search.bar_open);
    let edit = m.edit.as_ref().expect("Esc in the bar stays in edit mode");
    assert_eq!(
        (edit.cursor_line, edit.cursor_col),
        (3, 14),
        "cursor left on the second match"
    );
    // Typing replaces the selected match.
    press(&mut m, KeyCode::Char('z'));
    let edit = m.edit.as_ref().expect("still editing");
    assert_eq!(edit.lines[3].text, "        z_two();");
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn find_slash_types_text_in_edit_mode() {
    let (mut m, path) = temp_model("findslash", FIND_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    press(&mut m, KeyCode::Char('/'));
    assert!(!m.search.bar_open, "/ never opens the bar in edit mode");
    let edit = m.edit.as_ref().expect("still editing");
    assert!(edit.lines[0].text.contains('/'), "/ was typed: {:?}", edit.lines[0].text);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

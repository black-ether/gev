use super::*;
use crate::model::RowKind;
use crate::outline::finish;
use rrg::model::{Section, Stats, Tier};

#[test]
fn known_language_file_has_no_badge() {
    let model = Model::new(loaded_for("sample.rs", "fn main() {\n}\n"));
    // The header is exactly the path, as the CLI prints it.
    assert_eq!(model.rows[0].text, "sample.rs");
}

#[test]
fn invalid_outline_renders_tree_with_badge() {
    // Two overlapping sibling sections violate the partition
    // guarantee; no producer emits this exact shape, so build
    // it by hand. (Real producers do emit milder violations —
    // pp.ps1's overlapping chain-merge siblings — which is
    // why the policy is advisory.) Verification must still
    // run and surface the violation in the header, but the
    // tree renders: both sections appear as section rows,
    // not as a flat line list.
    let lines: Vec<String> = vec!["fn a() {".into(), "}".into()];
    let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
    let outline = FileOutline {
        path: "hand.rs".to_string(),
        lang: "rust".to_string(),
        total_lines: lines.len(),
        tier: Tier::Generic,
        hash: String::new(),
        sections: vec![
            Section::new("fn", "fn a() {", 1, 2),
            Section::new("fn", "fn a() {", 1, 2),
        ],
        stats,
        fallback_reason: None,
        lang_unknown: false,
    };
    let model = Model::new(finish(outline, lines));
    assert_eq!(model.nodes.len(), 2);
    // Header + one section row per sibling — a tree, not the
    // old flat fallback (which showed one body row per line).
    assert_eq!(model.rows.len(), 3);
    assert_eq!(
        model.rows[0].text,
        "hand.rs  [outline: sibling sections overlap near L1]"
    );
    assert!(model.rows[1..]
        .iter()
        .all(|r| matches!(r.kind, RowKind::Section { .. })));
    assert_eq!(model.rows[1].text, "1 ▶ | fn a() {");
    assert_eq!(model.rows[2].text, "1 ▶ | fn a() {");
}

fn expanded_set(m: &Model) -> Vec<Path> {
    let mut v: Vec<Path> = m.expanded.iter().cloned().collect();
    v.sort();
    v
}

#[test]
fn left_on_deep_body_line_collapses_innermost_section() {
    let mut m = nested_model();
    expand(&mut m, &[0]);
    expand(&mut m, &[0, 0]);
    expand(&mut m, &[0, 0, 0]);
    select_body(&mut m, 6); // stmt_c; — owned by c, two levels down
    press(&mut m, KeyCode::Left);
    // Only c collapsed, and the selection lands on its title.
    assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
    assert_eq!(selected_section_head(&m), Some(vec![0, 0, 0]));
}

#[test]
fn left_on_expanded_title_collapses_that_section() {
    let mut m = nested_model();
    expand(&mut m, &[0]);
    expand(&mut m, &[0, 0]);
    select_section(&mut m, &[0, 0]);
    press(&mut m, KeyCode::Left);
    assert_eq!(expanded_set(&m), vec![vec![0]]);
    assert_eq!(selected_section_head(&m), Some(vec![0, 0]));
}

#[test]
fn left_on_collapsed_title_collapses_its_parent() {
    let mut m = nested_model();
    expand(&mut m, &[0]);
    select_section(&mut m, &[0, 0]); // b, collapsed
    press(&mut m, KeyCode::Left);
    assert_eq!(expanded_set(&m), Vec::<Path>::new());
    assert_eq!(selected_section_head(&m), Some(vec![0]));
}

#[test]
fn left_at_top_level_with_nothing_expanded_is_noop() {
    let mut m = nested_model();
    select_section(&mut m, &[0]);
    let rows_before = m.rows.len();
    press(&mut m, KeyCode::Left);
    assert!(m.expanded.is_empty());
    assert_eq!(m.rows.len(), rows_before);
    assert_eq!(selected_section_head(&m), Some(vec![0]));
}

#[test]
fn right_on_collapsed_title_expands_it() {
    let mut m = nested_model();
    expand(&mut m, &[0]);
    select_section(&mut m, &[0, 0]);
    press(&mut m, KeyCode::Right);
    assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
    assert_eq!(selected_section_head(&m), Some(vec![0, 0]));
}

#[test]
fn right_on_body_line_expands_owning_sections_children() {
    let mut m = nested_model();
    expand(&mut m, &[0]);
    // Line 9 is a's own body line *below* b's whole range:
    // expanding b inserts rows above it, so this also pins
    // that the selection stays on the same row, not the
    // same index.
    select_body(&mut m, 9);
    press(&mut m, KeyCode::Right);
    assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
    match &m.rows[m.selected].kind {
        RowKind::Body { line_no, owner } => {
            assert_eq!(*line_no, 9);
            assert_eq!(owner, &vec![0]);
        }
        other => panic!("selection must stay on the line-9 body row, got {other:?}"),
    }
}

#[test]
fn right_on_nested_body_line_expands_that_sections_children() {
    let mut m = nested_model();
    expand(&mut m, &[0]);
    expand(&mut m, &[0, 0]);
    select_body(&mut m, 4); // stmt_b; — owned by b, not by a
    press(&mut m, KeyCode::Right);
    assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0], vec![0, 0, 0]]);
    match &m.rows[m.selected].kind {
        RowKind::Body { line_no, owner } => {
            assert_eq!(*line_no, 4);
            assert_eq!(owner, &vec![0, 0]);
        }
        other => panic!("selection must stay on the line-4 body row, got {other:?}"),
    }
}

#[test]
fn right_pressed_twice_reveals_the_second_level() {
    let mut m = nested_model();
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Right); // a itself expands
    assert_eq!(expanded_set(&m), vec![vec![0]]);
    assert_eq!(selected_section_head(&m), Some(vec![0]));
    press(&mut m, KeyCode::Right); // a's children expand: b
    assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
    // The second level (c's title) is now visible, and the
    // selection never moved off a's title.
    assert!(m
        .rows
        .iter()
        .any(|r| matches!(&r.kind, RowKind::Section { head, .. } if *head == vec![0, 0, 0])));
    assert_eq!(selected_section_head(&m), Some(vec![0]));
    // A third press is a no-op: a's *direct* children are
    // all expanded (c is b's child, not a's).
    press(&mut m, KeyCode::Right);
    assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
}

#[test]
fn right_on_expanded_title_expands_its_children() {
    let mut m = nested_model();
    expand(&mut m, &[0]);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Right);
    assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0]]);
    assert_eq!(selected_section_head(&m), Some(vec![0]));
}

#[test]
fn right_on_leaf_body_line_is_noop() {
    let mut m = nested_model();
    expand(&mut m, &[0]);
    expand(&mut m, &[0, 0]);
    expand(&mut m, &[0, 0, 0]);
    select_body(&mut m, 6); // owned by the leaf c
    let rows_before = m.rows.len();
    press(&mut m, KeyCode::Right);
    assert_eq!(expanded_set(&m), vec![vec![0], vec![0, 0], vec![0, 0, 0]]);
    assert_eq!(m.rows.len(), rows_before);
    match &m.rows[m.selected].kind {
        RowKind::Body { line_no, .. } => assert_eq!(*line_no, 6),
        other => panic!("selection must stay on the line-6 body row, got {other:?}"),
    }
}

#[test]
fn root_line_row_is_navigable_and_fold_keys_are_noops_on_it() {
    let (mut m, path) = temp_model("rootgap", TWO_ROOT_SRC);
    let gap = m
        .rows
        .iter()
        .position(|r| r.kind == (RowKind::RootLine { line_no: 4 }))
        .expect("root gap renders a numbered root line row");
    assert_eq!(m.rows[gap].text, "4   | ");
    // ↑/↓ land on it like any other row.
    m.selected = gap - 1;
    press(&mut m, KeyCode::Down);
    assert_eq!(m.selected, gap);
    press(&mut m, KeyCode::Down);
    assert_eq!(m.selected, gap + 1);
    press(&mut m, KeyCode::Up);
    assert_eq!(m.selected, gap);
    // → / ← on the owner-less row: no panic, no fold
    // change, selection stays put.
    let rows_before = m.rows.len();
    for code in [KeyCode::Right, KeyCode::Left] {
        press(&mut m, code);
        assert!(m.expanded.is_empty(), "{code:?} must not fold anything");
        assert_eq!(m.rows.len(), rows_before);
        assert_eq!(m.selected, gap);
        assert_eq!(m.rows[m.selected].kind, RowKind::RootLine { line_no: 4 });
    }
    // Enter on the gap row (Step 1): enters edit mode
    // on the section above the gap (a), with the buffer
    // covering a's range plus the trailing blank line
    // (lines 1..=4) and the cursor on the gap line.
    press(&mut m, KeyCode::Enter);
    let edit = m.edit.as_ref().expect("Enter on the gap enters edit mode");
    assert_eq!(edit.path, vec![0]);
    assert_eq!(edit.orig_range, (1, 4));
    assert_eq!(edit.lines.len(), 4);
    assert_eq!(edit.cursor_line, 3);
    assert!(!edit.dirty);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn edit_typing_stales_live_provider_and_refresh_recolours() {
    use crate::highlight::Group;
    let (mut m, path) = temp_model("livehl", TWO_ROOT_SRC);
    // Selection starts on a's title: Enter opens the
    // buffer, with a live provider attached and nothing
    // pending.
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_some());
    assert!(m.live.as_ref().is_some_and(|l| !l.is_stale()));
    assert_eq!(m.rehighlight_wait(), None);
    let edit_row = |m: &Model, index: usize| {
        m.rows
            .iter()
            .find(|r| r.kind == (RowKind::Edit { index }))
            .expect("edit row exists")
            .clone()
    };
    // At open, `fn` on buffer line 0 is a keyword.
    assert!(edit_row(&m, 0)
        .spans
        .iter()
        .any(|&(_, _, g)| g == Group::Keyword));
    // Typing `x` (making `xfn`) marks the provider
    // stale and starts the debounce — but the rendered
    // spans are still the at-open ones: keystrokes
    // never block on a highlight pass.
    press(&mut m, KeyCode::Char('x'));
    assert!(m.live.as_ref().is_some_and(|l| l.is_stale()));
    assert!(m.rehighlight_wait().is_some());
    assert!(edit_row(&m, 0)
        .spans
        .iter()
        .any(|&(_, _, g)| g == Group::Keyword));
    // After the debounce interval, the refresh runs the
    // whole-file engine: `xfn` is no longer a keyword,
    // and the pending wait clears.
    std::thread::sleep(crate::edit::REHIGHLIGHT_DEBOUNCE + Duration::from_millis(25));
    m.refresh_rehighlight_if_due();
    assert_eq!(m.rehighlight_wait(), None);
    assert!(!edit_row(&m, 0)
        .spans
        .iter()
        .any(|&(_, _, g)| g == Group::Keyword));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn powershell_edit_uses_static_spans_and_no_live_provider() {
    use crate::highlight::Group;
    let src = "function Get-Thing {\n    # a comment\n    Write-Output \"hello\"\n}\n";
    let (mut m, path) = temp_model_ext("psstatic", "ps1", src);
    assert_eq!(m.outline.lang, "powershell");
    // The syntect fallback coloured the file at open:
    // the comment line carries a Comment span.
    let open = m.highlights.clone().expect("fallback highlights at open");
    assert!(
        open.line(2).iter().any(|&(_, _, g)| g == Group::Comment),
        "comment line coloured at open: {:?}",
        open.line(2)
    );
    // Enter opens the buffer with NO live provider —
    // fallback languages stay on the Static provider, so
    // no re-highlight is ever pending.
    press(&mut m, KeyCode::Enter);
    assert!(m.edit.is_some());
    assert!(m.live.is_none());
    assert_eq!(m.rehighlight_wait(), None);
    let edit_row = |m: &Model, index: usize| {
        m.rows
            .iter()
            .find(|r| r.kind == (RowKind::Edit { index }))
            .expect("edit row exists")
            .clone()
    };
    let before = edit_row(&m, 0).spans.clone();
    assert!(!before.is_empty(), "buffer line 0 carries the at-open spans");
    // Type a character and run out the debounce: the
    // rendered spans are still exactly the at-open ones
    // (with the live engine, `xfunction` would have lost
    // its styling on refresh).
    press(&mut m, KeyCode::Char('x'));
    std::thread::sleep(crate::edit::REHIGHLIGHT_DEBOUNCE + Duration::from_millis(25));
    m.refresh_rehighlight_if_due();
    assert!(m.live.is_none());
    assert_eq!(edit_row(&m, 0).spans, before);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn c_toggles_compact_mode_and_keeps_selection_on_its_row() {
    let mut m = two_root_model();
    assert!(!m.compact);
    // Rows: header, a, root line 4, b.
    assert_eq!(m.rows.len(), 4);
    // Select b's title, then toggle: the root line row
    // vanishes and the selection follows b's row.
    select_section(&mut m, &[1]);
    press(&mut m, KeyCode::Char('c'));
    assert!(m.compact);
    assert_eq!(m.status.as_deref(), Some("compact: on"));
    assert_eq!(m.rows.len(), 3);
    assert!(
        m.rows
            .iter()
            .all(|r| !matches!(r.kind, RowKind::RootLine { .. }))
    );
    assert_eq!(selected_section_head(&m), Some(vec![1]));
    // Toggling back restores the truthful root, selection
    // still on b.
    press(&mut m, KeyCode::Char('c'));
    assert!(!m.compact);
    assert_eq!(m.status.as_deref(), Some("compact: off"));
    assert_eq!(m.rows.len(), 4);
    assert_eq!(selected_section_head(&m), Some(vec![1]));
}

#[test]
fn c_on_a_root_line_row_that_compact_removes_does_not_panic() {
    let mut m = two_root_model();
    m.selected = m
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::RootLine { .. }))
        .expect("root line row exists");
    press(&mut m, KeyCode::Char('c'));
    assert!(m.compact);
    // The anchored row is gone; the selection stays in
    // bounds on some other row.
    assert!(m.selected < m.rows.len());
    assert!(!matches!(m.rows[m.selected].kind, RowKind::RootLine { .. }));
}

#[test]
fn c_on_a_file_with_no_root_lines_still_reports_the_toggle() {
    // Two adjacent sections with no gap lines between
    // or around them: compact mode removes nothing, so
    // the toggle's only visible effect is its status
    // line — the case that read as a dead key.
    let src = "fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n";
    let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
    let sections = vec![
        Section::new("fn", "fn a() {", 1, 3),
        Section::new("fn", "fn b() {", 4, 6),
    ];
    let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
    let outline = FileOutline {
        path: "nogap.rs".to_string(),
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
    let rows_before = m.rows.len();
    press(&mut m, KeyCode::Char('c'));
    assert!(m.compact);
    assert_eq!(m.rows.len(), rows_before);
    assert_eq!(m.status.as_deref(), Some("compact: on"));
}

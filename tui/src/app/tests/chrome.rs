use super::super::render::{row_line, truncate_middle};
use super::*;
use crate::model::RowKind;

// ----- Chrome pass stage 2: framed rendering + footer -----

fn line_text(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

#[test]
fn desired_height_chrome_off_matches_the_old_formula_and_framed_adds_chrome() {
    let mut m = two_root_model(); // 4 rows, no status
    m.term_size = (80, 42);
    // Framed default: (4 - 1 header) + 2 border + 1 footer (hints on).
    assert_eq!(m.desired_height(), 6);
    // A status message reuses the footer row: no extra height.
    m.status = Some("saved".to_string());
    assert_eq!(m.desired_height(), 6);
    // Chrome-off: exactly the old formula.
    m.theme = chrome_off_theme().theme;
    assert_eq!(m.desired_height(), 5, "rows + 1 for the status");
    m.status = None;
    assert_eq!(m.desired_height(), 4, "rows, no status, no footer");
    // Chrome-off edit mode: EDIT_HINT still occupies its row.
    let (mut m, path) = temp_model("chromeheight", TWO_ROOT_SRC);
    m.theme = chrome_off_theme().theme;
    m.term_size = (80, 42);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert_eq!(m.status.as_deref(), Some(crate::edit::EDIT_HINT));
    let expected = (m.rows.len() as u16 + 1).min(m.cap());
    assert_eq!(m.desired_height(), expected);
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn first_rendered_index_skips_the_header_only_when_framed_at_the_top() {
    let mut m = two_root_model();
    assert!(m.framed());
    m.scroll = 0;
    assert_eq!(m.first_rendered_index(), 1);
    m.scroll = 3;
    assert_eq!(m.first_rendered_index(), 3);
    m.theme = chrome_off_theme().theme;
    m.scroll = 0;
    assert_eq!(m.first_rendered_index(), 0);
    m.scroll = 3;
    assert_eq!(m.first_rendered_index(), 3);
}

#[test]
fn footer_view_badges_carry_the_position_indicator_right_aligned() {
    use ratatui::style::Color;
    let mut m = two_root_model();
    // Width 110: with the `m comments`, `/ find` and
    // `a ask` badges added, the nine view badges
    // total 90 cells, and at narrower widths the
    // position indicator no longer fits beside
    // them — it yields, by the footer's designed
    // overflow rule. The indicator's right-alignment
    // is what this test pins, so it runs at a width
    // where it fits.
    let line = m.footer_line(110);
    let text = line_text(&line);
    assert!(text.starts_with(" ←/→ fold "), "badges first: {text:?}");
    for badge in [" Enter edit ", " / find ", " a ask ", " Ctrl+S save ", " c compact ", " m comments ", " q quit "] {
        assert!(text.contains(badge), "badge {badge:?} in {text:?}");
    }
    assert!(text.ends_with("line 1 / 7"), "indicator last: {text:?}");
    assert_eq!(UnicodeWidthStr::width(text.as_str()), 110);
    // Badge styling: black on the accent colour. The
    // badge is three spans now (pad, key, label); with
    // no segment overrides all three carry that style.
    for (i, segment) in [" ", "←/→", " fold "].iter().enumerate() {
        let span = &line.spans[i];
        assert_eq!(span.content.as_ref(), *segment);
        assert_eq!(span.style.fg, Some(Color::Black));
        assert_eq!(span.style.bg, Some(Color::LightBlue));
    }
    // After navigating to b's title (source line 5) the
    // indicator follows the selection.
    select_section(&mut m, &[1]);
    let text = line_text(&m.footer_line(110));
    assert!(text.ends_with("line 5 / 7"), "indicator follows: {text:?}");
}

#[test]
fn footer_status_message_takes_the_footer_over_badges() {
    let mut m = two_root_model();
    m.status = Some("saved".to_string());
    let text = line_text(&m.footer_line(80));
    assert!(text.starts_with("saved"), "status first: {text:?}");
    assert!(!text.contains("fold"), "no badges under a message: {text:?}");
    assert!(text.ends_with("line 1 / 7"));
    assert_eq!(UnicodeWidthStr::width(text.as_str()), 80);
    // A narrow footer drops the indicator, not the status.
    let text = line_text(&m.footer_line(10));
    assert_eq!(text, "saved");
}

#[test]
fn footer_edit_badges_and_position_follow_the_buffer_cursor() {
    let (mut m, path) = temp_model("chromefooter", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    // Status is EDIT_HINT, which is the hint state, not
    // a message: the edit-mode badges show instead.
    let text = line_text(&m.footer_line(80));
    for badge in [" Ctrl+S save ", " Esc discard ", " Ctrl+C copy ", " Ctrl+X cut "] {
        assert!(text.contains(badge), "badge {badge:?} in {text:?}");
    }
    assert!(!text.contains("fold"));
    assert!(text.ends_with("line 1 / 7"), "cursor on line 1: {text:?}");
    press(&mut m, KeyCode::Down);
    let text = line_text(&m.footer_line(80));
    assert!(text.ends_with("line 2 / 7"), "cursor on line 2: {text:?}");
    std::fs::remove_file(&path).expect("temp file is cleaned up");
    // Create session: the total is the buffer's line count.
    let (mut m, target, dir) = create_model("chromepos", "draft.rs");
    type_text(&mut m, "ab\ncd");
    let text = line_text(&m.footer_line(80));
    assert!(text.ends_with("line 2 / 2"), "create total: {text:?}");
    assert!(!target.exists());
    std::fs::remove_dir_all(&dir).expect("temp dir is cleaned up");
}

#[test]
fn footer_badges_with_no_hint_overrides_render_exactly_as_before() {
    // The chrome-pass equivalence, one level down:
    // with no hint_key / hint_label / hint_labels in
    // the theme, the segmented badges produce the same
    // text as the old single-string badges, and every
    // badge cell carries the one badge style.
    let m = two_root_model();
    // Width 110, as in the indicator test above: the
    // nine badges leave no room for the indicator
    // at 80 (or at 100, since the `a ask` badge).
    let line = m.footer_line(110);
    let text = line_text(&line);
    let old_badges = " ←/→ fold  Enter edit  / find  a ask  Ctrl+S save  c compact  m comments  t theme  q quit ";
    assert!(text.starts_with(old_badges), "badge text: {text:?}");
    assert!(text.ends_with("line 1 / 7"));
    assert_eq!(UnicodeWidthStr::width(text.as_str()), 110);
    let badge_style = ratatui::style::Style::default()
        .fg(ratatui::style::Color::Black)
        .bg(ratatui::style::Color::LightBlue);
    // Nine badges × three spans (pad, key, label), all
    // in the badge style; only the alignment pad and
    // the indicator are unstyled.
    let styled: Vec<_> = line
        .spans
        .iter()
        .filter(|s| s.style.bg == Some(ratatui::style::Color::LightBlue))
        .collect();
    assert_eq!(styled.len(), 27);
    assert!(styled.iter().all(|s| s.style == badge_style));
    // A model whose theme came from an empty file
    // (no overrides anywhere) renders the identical
    // line, spans included.
    let mut m2 = two_root_model();
    m2.theme = crate::theme::load_from_str("", None).theme;
    assert_eq!(m2.footer_line(110), line);
}

#[test]
fn footer_hint_segments_take_theme_styles_and_renamed_labels() {
    use ratatui::style::{Color, Modifier};
    let mut m = two_root_model();
    m.theme = crate::theme::load_from_str(
        "[ui]\nhint_key = { color = \"white\", bold = true }\nhint_label = \"red\"\n[ui.hint_labels]\nquit = \"exit\"\nfold = \"\"\n",
        None,
    )
    .theme;
    // Width 100, as in the indicator test above: the
    // eight badges leave no room for the indicator
    // at 80.
    let line = m.footer_line(100);
    let text = line_text(&line);
    // The renamed label shows; the hidden one is gone
    // (its key and padding remain).
    assert!(text.contains(" q exit "), "renamed quit: {text:?}");
    assert!(!text.contains("fold"), "fold label hidden: {text:?}");
    assert!(text.contains(" ←/→ "), "fold key stays: {text:?}");
    assert!(text.ends_with("line 1 / 7"));
    // The key segment: white + bold over the badge's
    // black-on-accent base (the bg survives the patch).
    let key = line
        .spans
        .iter()
        .find(|s| s.content.as_ref() == "Ctrl+S")
        .expect("the save key is its own span");
    assert_eq!(key.style.fg, Some(Color::White));
    assert_eq!(key.style.bg, Some(Color::LightBlue));
    assert!(key.style.add_modifier.contains(Modifier::BOLD));
    // The label segment: red, no bold.
    let label = line
        .spans
        .iter()
        .find(|s| s.content.as_ref() == " save ")
        .expect("the save label is its own span");
    assert_eq!(label.style.fg, Some(Color::Red));
    assert_eq!(label.style.bg, Some(Color::LightBlue));
    assert!(!label.style.add_modifier.contains(Modifier::BOLD));
    // The padding keeps the unpatched badge style.
    let pad = &line.spans[0];
    assert_eq!(pad.content.as_ref(), " ");
    assert_eq!(pad.style.fg, Some(Color::Black));
}

#[test]
fn footer_edit_hints_rename_by_the_same_ids() {
    let (mut m, path) = temp_model("hintrename", TWO_ROOT_SRC);
    m.theme = crate::theme::load_from_str(
        "[ui.hint_labels]\ndiscard = \"drop\"\n",
        None,
    )
    .theme;
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    let text = line_text(&m.footer_line(80));
    assert!(text.contains(" Esc drop "), "renamed discard: {text:?}");
    assert!(!text.contains("discard"));
    // Untouched hints keep their built-in labels.
    assert!(text.contains(" Ctrl+C copy "));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn footer_hint_ids_are_the_themes_known_ids() {
    // Every id the footer can render is one the theme
    // parser accepts in [ui.hint_labels] — the two
    // lists cannot drift apart silently.
    for &(id, _, _) in VIEW_HINTS.iter().chain(EDIT_HINTS.iter()) {
        assert!(crate::theme::HINT_IDS.contains(&id), "hint id {id}");
    }
}

#[test]
fn footer_hints_off_in_edit_mode_is_the_plain_edit_hint_line() {
    let (mut m, path) = temp_model("chromeplain", TWO_ROOT_SRC);
    m.theme = chrome_off_theme().theme;
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    assert!(m.has_footer_row(), "the plain hint still occupies a row");
    assert!(!m.footer_active(), "no message and hints off");
    assert_eq!(
        line_text(&m.footer_line(80)),
        crate::edit::EDIT_HINT,
        "exactly the pre-chrome status line, no indicator"
    );
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn framed_mouse_click_toggles_the_section_under_the_inset_and_ignores_chrome() {
    let mut m = two_root_model();
    set_viewport_framed(&mut m, 80, 24, 0);
    // Rows on screen: border/title row 0, a at 1, the
    // root line at 2, b at 3, footer at 22, bottom
    // border at 23.
    let rows_before = m.rows.len();
    for row in [0u16, 22, 23] {
        mouse_down(&mut m, 2, row);
        mouse_up(&mut m, 2, row);
        assert_eq!(m.rows.len(), rows_before, "click on chrome row {row} does nothing");
        assert!(m.expanded.is_empty());
    }
    // Clicking b's title (screen row 3) selects and expands it.
    mouse_down(&mut m, 2, 3);
    mouse_up(&mut m, 2, 3);
    assert_eq!(selected_section_head(&m), Some(vec![1]));
    assert!(m.expanded.contains(&vec![1]));
    assert!(m.rows.len() > rows_before, "b's body lines appear");
}

#[test]
fn framed_edit_mouse_click_maps_through_the_border_inset() {
    let (mut m, path) = temp_model("chromemouse", TWO_ROOT_SRC);
    select_section(&mut m, &[0]);
    press(&mut m, KeyCode::Enter);
    set_viewport_framed(&mut m, 80, 24, 0);
    // The top border row is not content.
    mouse_down(&mut m, 13, 0);
    mouse_up(&mut m, 13, 0);
    assert_eq!(edit_cursor(&m), (0, 0));
    // Buffer line 1 renders on screen row 2 (content
    // starts at y=1 with row index 1); its 'x' is at
    // content col 12, i.e. screen col 13 with the inset.
    mouse_down(&mut m, 13, 2);
    mouse_up(&mut m, 13, 2);
    assert_eq!(edit_cursor(&m), (1, 4));
    std::fs::remove_file(&path).expect("temp file is cleaned up");
}

#[test]
fn row_line_accents_only_the_fold_marker_before_the_bar() {
    use ratatui::style::Color;
    let row = plain_row("1 ▶ | fn a() {", RowKind::Section { head: vec![0], depth: 1 });
    let line = row_line(&row, false, &Theme::built_in());
    let marker = line
        .spans
        .iter()
        .find(|s| s.content.as_ref() == "▶")
        .expect("the marker is its own run");
    assert_eq!(marker.style.fg, Some(Color::LightBlue));
    // A ▶ after the `|` is content, not a marker: no accent.
    let row = plain_row("1   | x ▶ y", RowKind::RootLine { line_no: 1 });
    let line = row_line(&row, false, &Theme::built_in());
    assert!(line
        .spans
        .iter()
        .all(|s| s.style.fg != Some(Color::LightBlue)));
}

#[test]
fn truncate_middle_keeps_both_ends() {
    assert_eq!(truncate_middle("short", 10), "short");
    assert_eq!(truncate_middle("abcdefghij", 5), "ab…ij");
    assert_eq!(truncate_middle("abcdefghij", 1), "…");
    assert_eq!(truncate_middle("abcdefghij", 0), "");
}

#[test]
fn chrome_off_draw_is_the_legacy_frame() {
    let mut m = two_root_model();
    m.theme = chrome_off_theme().theme;
    let lines = draw_text(&mut m, 20, 4);
    assert_eq!(
        lines,
        vec!["two.rs", "1 ▶ | fn a() {", "4   |", "5 ▶ | fn b() {"]
    );
}

#[test]
fn framed_draw_puts_the_header_in_the_title_and_badges_in_the_footer() {
    let mut m = two_root_model();
    // Width 110 (was 100, was 80): the `m comments`
    // and `a ask` badges leave no room for the footer
    // position indicator at narrower framed widths —
    // it yields by design there.
    let lines = draw_text(&mut m, 110, 6);
    assert!(lines[0].starts_with('╭'), "rounded top border: {:?}", lines[0]);
    assert!(lines[0].contains("two.rs"), "header is the title: {:?}", lines[0]);
    assert!(lines[1].contains("1 ▶ | fn a() {"), "first content row: {:?}", lines[1]);
    assert!(
        !lines[1..4].iter().any(|l| l.contains("two.rs")),
        "the header is not also a content row"
    );
    assert!(lines[4].contains("←/→ fold"), "footer badges: {:?}", lines[4]);
    assert!(lines[4].contains("line 1 / 7"), "footer position: {:?}", lines[4]);
    assert!(lines[5].starts_with('╰'), "bottom border: {:?}", lines[5]);
}

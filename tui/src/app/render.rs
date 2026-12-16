//! Rendering: turning the model into a ratatui frame.
//!
//! The free functions that build lines and paint the
//! frame — the row renderer, the clip marker, text
//! wrapping, and `draw` itself, which the terminal
//! runtime calls once per frame. Everything here reads
//! the model; none of it mutates state except where
//! `draw` has always recorded frame-derived facts back
//! (the frame area, the selection's extracted text).

use std::borrow::Cow;

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::highlight::Group;
use crate::model::Row;
use crate::theme::{BorderStyle, Theme};

use super::Model;

pub(super) fn right_align_pad(left: &str, indicator: &str, width: usize) -> Option<usize> {
    right_align_pad_width(UnicodeWidthStr::width(left), indicator, width)
}

pub(super) fn right_align_pad_width(left_width: usize, indicator: &str, width: usize) -> Option<usize> {
    let iw = UnicodeWidthStr::width(indicator);
    if left_width + 1 + iw > width {
        None
    } else {
        Some(width - left_width - iw)
    }
}

/// Truncate `text` in the MIDDLE with `…` when its display
/// width exceeds `width`: the head and tail are kept, the
/// middle is cut. Used for the border title (the file
/// header), whose ends — the path's start and its badges —
/// are both informative.
pub(super) fn truncate_middle(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= width {
        return text.to_string();
    }
    if width == 1 {
        return "…".to_string();
    }
    let budget = width - 1; // the ellipsis takes one cell
    let left_budget = budget / 2;
    let right_budget = budget - left_budget;
    let mut left = String::new();
    let mut used = 0usize;
    for c in text.chars() {
        let w = UnicodeWidthChar::width(c).unwrap_or(0);
        if used + w > left_budget {
            break;
        }
        used += w;
        left.push(c);
    }
    let mut right = String::new();
    let mut used = 0usize;
    for c in text.chars().rev() {
        let w = UnicodeWidthChar::width(c).unwrap_or(0);
        if used + w > right_budget {
            break;
        }
        used += w;
        right.insert(0, c);
    }
    format!("{left}…{right}")
}

/// The view-mode clip marker (long-line handling, Feature
/// 2): when a row's display width exceeds the frame width,
/// the row would be hard-clipped at the right edge with no
/// sign anything was cut — so the LAST visible cell shows
/// `…` (the same glyph `--dump` uses for truncated
/// descriptions), replacing the final visible glyph.
///
/// Purely a frame-render behaviour, applied in `draw` to
/// view-mode rows only (section headers, body rows,
/// root-line rows and the file header alike): the model's
/// row text never changes, `--dump` output and the goldens
/// are untouched, and edit mode is not affected (its buffer
/// soft-wraps instead — Feature 1). A row that fits, or
/// fills the width exactly, is returned unchanged: the
/// marker appears if and only if the row is clipped.
///
/// Widths are terminal display widths (`unicode_width`,
/// the same measure ratatui clips by), never byte or char
/// counts, so a multi-byte glyph is never split: glyphs are
/// kept whole while they fit in the cells before the
/// marker's cell; a wide glyph that would straddle the
/// boundary is dropped and the gap padded with spaces, so
/// the marker always lands exactly in the last cell.
pub(super) fn with_clip_marker(row: &Row, width: usize) -> Cow<'_, Row> {
    if width == 0 {
        return Cow::Borrowed(row);
    }
    let total: usize = row
        .text
        .chars()
        .map(|c| UnicodeWidthChar::width(c).unwrap_or(0))
        .sum();
    if total <= width {
        return Cow::Borrowed(row);
    }
    // Reserve the last cell for the marker; keep whole
    // glyphs while they fit before it.
    let limit = width - 1;
    let mut used = 0usize;
    let mut keep = 0usize; // glyphs kept, in characters
    for ch in row.text.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > limit {
            break;
        }
        used += w;
        keep += 1;
    }
    let mut text: String = row.text.chars().take(keep).collect();
    // A wide glyph dropped at the boundary leaves a gap:
    // pad it so the marker sits in the last cell exactly.
    text.extend(std::iter::repeat_n(' ', limit - used));
    text.push('…');
    // Styled spans are character offsets over the row text:
    // clamp them to the kept prefix (a span crossing the
    // boundary is cut at it, one past it is dropped), so
    // `row_line`'s slicing stays in bounds. The marker
    // itself is unstyled, like the gutter prefix.
    let spans = row
        .spans
        .iter()
        .filter_map(|&(s, e, group)| {
            if s >= keep {
                None
            } else {
                Some((s, e.min(keep), group))
            }
        })
        .collect();
    // The find overlay clamps the same way.
    let search = row
        .search
        .iter()
        .filter_map(|&(s, e, current)| {
            if s >= keep {
                None
            } else {
                Some((s, e.min(keep), current))
            }
        })
        .collect();
    Cow::Owned(Row {
        text,
        kind: row.kind.clone(),
        spans,
        reversed: row.reversed,
        search,
    })
}

/// One row as a ratatui line: the text is cut into runs of
/// equal (highlight group, reversed) cells — unstyled gaps
/// (the gutter prefix included) in the default style,
/// styled runs in their group's style. REVERSED is added
/// over a run when the whole row is the viewer's selection
/// (`selected`), or when the run lies inside the row's
/// text-selection overlay (`Row::reversed`, edit mode) —
/// in both cases over whatever style the cells already
/// carry, coloured or not.
pub(super) fn row_line(row: &Row, selected: bool, theme: &Theme) -> Line<'static> {
    let n = row.text.chars().count();
    if n == 0 {
        let base = if selected {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        return Line::from(Span::styled(row.text.clone(), base));
    }
    // Per-cell highlight group (spans are the only source;
    // later spans win, as in `expand_tabs_styled`).
    let mut groups: Vec<Option<Group>> = vec![None; n];
    for &(s, e, g) in &row.spans {
        for cell in groups.iter_mut().take(e.min(n)).skip(s) {
            *cell = Some(g);
        }
    }
    // Per-cell reversed flag: the whole-row selection, or
    // the text-selection overlay range.
    let mut reversed = vec![selected; n];
    if let Some((s, e)) = row.reversed {
        for cell in reversed.iter_mut().take(e.min(n)).skip(s) {
            *cell = true;
        }
    }
    // Per-cell find overlay (see `Row::search`): a match
    // cell, flagged when it is the current match. Empty
    // on every searchless row, which therefore renders
    // exactly as before find existed.
    let mut searches: Vec<Option<bool>> = vec![None; n];
    for &(s, e, current) in &row.search {
        for cell in searches.iter_mut().take(e.min(n)).skip(s) {
            *cell = Some(current);
        }
    }
    // Per-cell fold-marker flag (chrome pass): a `▶`/`▼`
    // before the row's first `|` is the fold marker in the
    // gutter; it takes the theme's accent foreground.
    let chars: Vec<char> = row.text.chars().collect();
    let bar = chars.iter().position(|&c| c == '|').unwrap_or(n);
    let marker: Vec<bool> = chars
        .iter()
        .enumerate()
        .map(|(i, &c)| i < bar && (c == '▶' || c == '▼'))
        .collect();
    // Character index → byte index into `row.text`.
    let mut byte_idx: Vec<usize> = row.text.char_indices().map(|(b, _)| b).collect();
    byte_idx.push(row.text.len());
    let text = &row.text;
    let mut spans: Vec<Span> = Vec::new();
    let mut i = 0;
    while i < n {
        let (g, r, mk, srch) = (groups[i], reversed[i], marker[i], searches[i]);
        let mut j = i + 1;
        while j < n
            && groups[j] == g
            && reversed[j] == r
            && marker[j] == mk
            && searches[j] == srch
        {
            j += 1;
        }
        let mut style = match g {
            Some(g) => theme.style(g),
            None => Style::default(),
        };
        if let Some(current) = srch {
            // A match patches its style over the syntax
            // group (the [ui] entries set both colors, so
            // the match reads as a solid block); the
            // current match takes the stronger entry.
            style = style.patch(if current {
                theme.ui().search_current
            } else {
                theme.ui().search_match
            });
        }
        if mk {
            // Accent foreground only: the run's background
            // and other style aspects are preserved.
            style = style.fg(theme.ui().accent);
        }
        if r {
            style = style.add_modifier(Modifier::REVERSED);
        }
        spans.push(Span::styled(
            text[byte_idx[i]..byte_idx[j]].to_string(),
            style,
        ));
        i = j;
    }
    Line::from(spans)
}

pub(super) fn draw_scrollbar(
    frame: &mut Frame,
    rect: Rect,
    max: usize,
    offset: usize,
    style: Style,
) {
    let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
        .begin_symbol(None)
        .end_symbol(None)
        .track_symbol(Some("│"))
        .thumb_symbol("█")
        .thumb_style(style);
    let mut state = ScrollbarState::new(max + 1)
        .position(offset)
        .viewport_content_length(rect.height as usize);
    frame.render_stateful_widget(bar, rect, &mut state);
}

pub(super) fn draw(frame: &mut Frame, model: &mut Model) {
    let area = frame.area();
    model.area = area;
    model.clamp_scroll();
    let ui = model.theme.ui().clone();
    let framed = model.framed();
    // The outer area gets the border when framed; the
    // content and footer live in the block's inner area.
    // Unframed, the inner area is the whole area.
    let inner = if framed {
        let mut border_style = Style::default().fg(ui.accent);
        if let Some(bg) = ui.chrome_background {
            border_style = border_style.bg(bg);
        }
        let mut block_style = Style::default();
        if let Some(bg) = ui.chrome_background {
            block_style = block_style.bg(bg);
        }
        let title = truncate_middle(
            &model.header,
            area.width.saturating_sub(2) as usize,
        );
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(match ui.border {
                BorderStyle::Rounded => BorderType::Rounded,
                _ => BorderType::Plain,
            })
            .border_style(border_style)
            .style(block_style)
            .title(title);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        inner
    } else {
        area
    };
    // The shortcut grid overlay (C3.3B) occupies the full existing
    // application viewport (inside the outer chrome). Underlying
    // panes are not rendered while it is up and their mouse hits
    // are cleared; the overlay records its own tile geometry.
    if let Some(overlay) = model.shortcut_grid.as_mut() {
        super::shortcut_grid::draw_overlay(overlay, frame, inner);
        model.ai.outer_rect = None;
        model.ai.rect = None;
        model.ai.thinking_hits.clear();
        model.ai.dropdown_hits.clear();
        model.ai.form_hits.clear();
        return;
    }
    // The find bar, when open, takes the inner area's
    // first row; the content and footer split what is
    // below it.
    let bar_layout = if model.search.bar_open && inner.height > 0 {
        Some(model.bar_layout(inner.width as usize))
    } else {
        None
    };
    let (bar_rect, inner) = if bar_layout.is_some() {
        (
            Some(Rect::new(inner.x, inner.y, inner.width, 1)),
            Rect::new(
                inner.x,
                inner.y + 1,
                inner.width,
                inner.height.saturating_sub(1),
            ),
        )
    } else {
        (None, inner)
    };
    // Split the inner area: the footer row is its last row
    // when a footer renders; the content gets the rest.
    let has_footer = model.has_footer_row();
    let (content_rect, footer_rect) = if has_footer && inner.height > 0 {
        let footer = Rect::new(
            inner.x,
            inner.y + inner.height - 1,
            inner.width,
            1,
        );
        let content = Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(1),
        );
        (content, Some(footer))
    } else {
        (inner, None)
    };
    // The dedicated repository bar (L4.3c.1) is its own single
    // row above the footer, independent of the AI panel. When
    // hidden (preference) or no repository metadata exists it
    // takes no row at all, so the content reclaims the space.
    let (content_rect, repo_rect) = if model.repo_bar_shown() && content_rect.height > 0 {
        let repo = Rect::new(
            content_rect.x,
            content_rect.y + content_rect.height - 1,
            content_rect.width,
            1,
        );
        let content = Rect::new(
            content_rect.x,
            content_rect.y,
            content_rect.width,
            content_rect.height - 1,
        );
        (content, Some(repo))
    } else {
        (content_rect, None)
    };
    // The AI panel, when open, takes the content area's
    // bottom rows (still above the repository bar and footer);
    // the outline keeps what is above it.
    let ph = model.visible_panel_rows(content_rect.height as usize) as u16;
    let (content_rect, panel_rect) = if ph > 0 {
        (
            Rect::new(
                content_rect.x,
                content_rect.y,
                content_rect.width,
                content_rect.height - ph,
            ),
            Some(Rect::new(
                content_rect.x,
                content_rect.y + content_rect.height - ph,
                content_rect.width,
                ph,
            )),
        )
    } else {
        model.ai.outer_rect = None;
        model.ai.rect = None;
        model.ai.thinking_hits.clear();
        model.ai.dropdown_hits.clear();
        model.ai.form_hits.clear();
        (content_rect, None)
    };
    let first = model.first_rendered_index();
    let end = (first + content_rect.height as usize).min(model.rows.len());
    let mut lines: Vec<Line> = Vec::with_capacity(end.saturating_sub(first));
    // View mode only: a row wider than the content gets the
    // clip marker (see `with_clip_marker`). An edit session
    // renders its buffer soft-wrapped (Feature 1) and its
    // other rows as before — no marker while editing.
    let view_mode = model.edit.is_none();
    let chrome_rows = usize::from(framed);
    let outline_max = model
        .rows
        .len()
        .saturating_sub(chrome_rows + content_rect.height as usize);
    let outline_bar = view_mode && content_rect.width > 1 && outline_max > 0;
    let mut text_rect = content_rect;
    text_rect.width -= u16::from(outline_bar);
    // While a text selection is active in the edit buffer,
    // the whole-row selection reversal steps aside: the
    // reversed cells are exactly the selected ones (each
    // edit row's `Row::reversed` overlay), with the
    // terminal cursor marking the active end.
    let text_selection = model
        .edit
        .as_ref()
        .is_some_and(|e| e.has_selection());
    for (i, row) in model.rows[first..end].iter().enumerate() {
        let row = if view_mode {
            with_clip_marker(row, text_rect.width as usize)
        } else {
            Cow::Borrowed(row)
        };
        lines.push(row_line(
            &row,
            !view_mode && first + i == model.selected && !text_selection,
            &model.theme,
        ));
    }
    // The content's base style carries the theme's overall
    // background, so padded / empty cells are tinted too.
    let mut content_style = Style::default();
    if let Some(bg) = ui.background {
        content_style = content_style.bg(bg);
    }
    frame.render_widget(Paragraph::new(lines).style(content_style), text_rect);
    if let Some(footer) = footer_rect {
        let mut footer_style = Style::default();
        if let Some(bg) = ui.chrome_background {
            footer_style = footer_style.bg(bg);
        }
        let line = model.footer_line(footer.width as usize);
        frame.render_widget(Paragraph::new(line).style(footer_style), footer);
    }
    if let (Some(rect), Some(layout)) = (bar_rect, &bar_layout) {
        frame.render_widget(Paragraph::new(layout.line.clone()), rect);
    }
    if let Some(repo) = repo_rect {
        let mut repo_style = Style::default();
        if let Some(bg) = ui.chrome_background {
            repo_style = repo_style.bg(bg);
        }
        let line = model.repo_bar_line(repo.width as usize);
        frame.render_widget(Paragraph::new(line).style(repo_style), repo);
    }
    // The AI panel renders last among the regions; it
    // reports the input cursor's position for the
    // terminal cursor below.
    let ai_cursor = panel_rect.and_then(|rect| model.render_ai_panel(frame, rect));
    // The terminal cursor: in the AI panel's input while
    // the panel is open; in the find bar while that is
    // open; otherwise, while editing, at the buffer
    // cursor when it is visible. In view mode the cursor
    // sits in the line-number gutter.
    if let Some(pos) = ai_cursor {
        frame.set_cursor_position(pos);
    } else if let (Some(rect), Some(layout)) = (bar_rect, &bar_layout) {
        if let Some(col) = layout.cursor_col {
            frame.set_cursor_position((rect.x.saturating_add(col as u16), rect.y));
        }
    } else if let Some((row, col)) = model.cursor_pos.or(view_mode.then_some((model.selected, 0))) {
        if row >= first && row < end && col < content_rect.width {
            frame.set_cursor_position((
                content_rect.x.saturating_add(col),
                content_rect.y + (row - first) as u16,
            ));
        }
    }
    // A rendered-text selection is painted over the
    // finished frame, and its text re-extracted from
    // the same buffer: the buffer is the ground truth
    // of what is on screen, so the highlight and the
    // Ctrl+C copy can never drift apart.
    if let Some(sel) = model.selection {
        let region = match sel.region {
            crate::textsel::SelRegion::Outline => Some(text_rect),
            crate::textsel::SelRegion::Panel => panel_rect,
        };
        if let Some(rect) = region {
            model.selection_text =
                crate::textsel::selection_text(frame.buffer_mut(), &sel, rect);
            crate::textsel::paint_selection(frame.buffer_mut(), &sel, rect);
        }
    } else if model.view_selection.is_some() {
        model.selection_text.clear();
        if let Some(sel) = model.section_text_selection(first, text_rect) {
            model.selection_text =
                crate::textsel::selection_text(frame.buffer_mut(), &sel, text_rect);
            crate::textsel::paint_selection(frame.buffer_mut(), &sel, text_rect);
        }
    }
    let thumb = Style::default().fg(ui.accent);
    if outline_bar {
        draw_scrollbar(
            frame,
            content_rect,
            outline_max,
            first.saturating_sub(chrome_rows),
            thumb,
        );
    }
    if panel_rect.is_some() {
        model.draw_ai_scrollbar(frame, thumb);
    }
}

/// Word-wrap one source line to `width` cells, preserving
/// it verbatim when it fits (answer code stays readable);
/// an overlong line breaks at its last in-width space, or
/// hard-breaks when there is none.
pub(super) fn wrap_line(line: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![line.to_string()];
    }
    let mut out = Vec::new();
    let mut rest = line.to_string();
    loop {
        if UnicodeWidthStr::width(rest.as_str()) <= width {
            out.push(rest);
            break;
        }
        let mut acc = 0usize;
        let mut last_space: Option<usize> = None;
        let mut cut = rest.len();
        for (i, ch) in rest.char_indices() {
            let w = UnicodeWidthChar::width(ch).unwrap_or(0);
            if acc + w > width {
                cut = i;
                break;
            }
            acc += w;
            if ch == ' ' {
                last_space = Some(i);
            }
        }
        let (head, tail) = match last_space.filter(|&sp| sp > 0) {
            Some(sp) => (rest[..sp].to_string(), rest[sp + 1..].to_string()),
            None => (rest[..cut].to_string(), rest[cut..].to_string()),
        };
        out.push(head);
        if tail.is_empty() {
            break;
        }
        rest = tail;
    }
    out
}

/// Word-wrap a whole text, source line by source line.
pub(super) fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        out.extend(wrap_line(line, width));
    }
    out
}

//! Rendered-text selection for view mode and the AI
//! panel: a mouse drag selects what is on screen, and
//! Ctrl+C copies it.
//!
//! gev captures the mouse (for row clicks and wheel
//! scrolling), so the terminal's own drag selection
//! cannot see the text while gev runs. This module is
//! the viewer's replacement. A selection is over
//! RENDERED cells — built from, and painted onto, the
//! frame buffer at draw time — never over the source
//! model: what you select is exactly what you see,
//! folds, wrapping and all. It is also region-bound:
//! a drag that starts in the outline stays in the
//! outline, and one that starts in the AI panel stays
//! in the panel (see `app`'s press handling).
//!
//! The terminal's native selection remains available
//! alongside: in most terminals (Windows Terminal
//! included) Shift+drag bypasses the application's
//! mouse capture entirely.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

/// Which screen region a selection belongs to. The
/// drag that creates a selection never crosses from
/// one region into the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelRegion {
    /// The outline rows (structure or comments view).
    Outline,
    /// The AI conversation panel.
    Panel,
}

/// A rendered-text selection: two terminal cells,
/// `(column, row)`, in either order — `anchor` is
/// where the drag started, `end` is its active end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSelection {
    pub region: SelRegion,
    pub anchor: (u16, u16),
    pub end: (u16, u16),
}

impl TextSelection {
    /// The selection in reading order: the earlier
    /// cell first (row-major: top row first, then
    /// column).
    pub fn bounds(&self) -> ((u16, u16), (u16, u16)) {
        let (a, b) = (self.anchor, self.end);
        if (a.1, a.0) <= (b.1, b.0) {
            (a, b)
        } else {
            (b, a)
        }
    }
}

/// The drag threshold: a press becomes a selection
/// once the pointer has moved at least two cells
/// (Manhattan distance) from the press point. A
/// one-cell slip is still a click, so ordinary clicks
/// keep their exact old behaviour.
pub fn drag_crossed(anchor: (u16, u16), at: (u16, u16)) -> bool {
    let dx = anchor.0.abs_diff(at.0) as u32;
    let dy = anchor.1.abs_diff(at.1) as u32;
    dx + dy >= 2
}

/// The per-row cell ranges a selection covers inside
/// `region`: `(row, first_col, last_col)`, inclusive,
/// clamped to the region rect — rows outside it and
/// columns past its edges never contribute.
fn segments(sel: &TextSelection, region: Rect) -> Vec<(u16, u16, u16)> {
    let mut out = Vec::new();
    if region.width == 0 || region.height == 0 {
        return out;
    }
    let right = region.x + region.width - 1;
    let bottom = region.y + region.height - 1;
    let ((sx, sy), (ex, ey)) = sel.bounds();
    for row in sy..=ey {
        if row < region.y || row > bottom {
            continue;
        }
        let from = if row == sy {
            sx.max(region.x)
        } else {
            region.x
        };
        let to = if row == ey { ex.min(right) } else { right };
        if from <= to {
            out.push((row, from, to));
        }
    }
    out
}

/// The screen rows a selection covers inside
/// `region`, in order — the row half of `segments`.
/// The AI ask-on-selection mapping walks these rows to
/// find the source lines behind them.
pub fn covered_rows(sel: &TextSelection, region: Rect) -> Vec<u16> {
    segments(sel, region)
        .into_iter()
        .map(|(row, _, _)| row)
        .collect()
}

/// Whether the cell `(column, row)` lies inside the
/// selection's covered span within `region` — the
/// right-click hit test for ask-on-selection.
pub fn contains(sel: &TextSelection, region: Rect, column: u16, row: u16) -> bool {
    segments(sel, region)
        .into_iter()
        .any(|(r, from, to)| r == row && column >= from && column <= to)
}

/// The selected text: the buffer's symbols over the
/// selection, one line per row, each row's trailing
/// padding trimmed. Wide-grapheme continuation cells
/// (`skip`) contribute nothing — the grapheme itself
/// rides on its first cell.
pub fn selection_text(buf: &Buffer, sel: &TextSelection, region: Rect) -> String {
    let mut lines = Vec::new();
    for (row, from, to) in segments(sel, region) {
        let mut s = String::new();
        for col in from..=to {
            let cell = &buf[(col, row)];
            if cell.diff_option == ratatui::buffer::CellDiffOption::Skip {
                continue;
            }
            s.push_str(cell.symbol());
        }
        lines.push(s.trim_end().to_string());
    }
    lines.join("\n")
}

/// Paint the selection over the finished frame:
/// REVERSED added to every covered cell — the same
/// styling the edit buffer's text selection uses
/// (see `model::Row::reversed`).
pub fn paint_selection(buf: &mut Buffer, sel: &TextSelection, region: Rect) {
    let style = Style::default().add_modifier(Modifier::REVERSED);
    for (row, from, to) in segments(sel, region) {
        for col in from..=to {
            buf[(col, row)].set_style(style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer_with(rows: &[&str], w: u16) -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, rows.len() as u16));
        for (i, row) in rows.iter().enumerate() {
            buf.set_string(0, i as u16, *row, Style::default());
        }
        buf
    }

    fn sel(region: SelRegion, anchor: (u16, u16), end: (u16, u16)) -> TextSelection {
        TextSelection {
            region,
            anchor,
            end,
        }
    }

    #[test]
    fn drag_threshold_is_two_cells_manhattan() {
        assert!(!drag_crossed((5, 5), (5, 5)));
        assert!(!drag_crossed((5, 5), (6, 5)));
        assert!(!drag_crossed((5, 5), (5, 6)));
        assert!(drag_crossed((5, 5), (7, 5)));
        assert!(drag_crossed((5, 5), (5, 7)));
        assert!(drag_crossed((5, 5), (6, 6)));
        assert!(drag_crossed((5, 5), (3, 4)));
    }

    #[test]
    fn bounds_normalise_either_drag_direction() {
        let s = sel(SelRegion::Outline, (8, 4), (2, 1));
        assert_eq!(s.bounds(), ((2, 1), (8, 4)));
        let s = sel(SelRegion::Outline, (2, 1), (8, 4));
        assert_eq!(s.bounds(), ((2, 1), (8, 4)));
        // Same row: the column decides.
        let s = sel(SelRegion::Panel, (9, 3), (4, 3));
        assert_eq!(s.bounds(), ((4, 3), (9, 3)));
    }

    #[test]
    fn text_reads_the_covered_cells_row_by_row() {
        let buf = buffer_with(&["alpha one", "beta two", "gamma three"], 12);
        let region = Rect::new(0, 0, 12, 3);
        // A forward drag across parts of three rows.
        let s = sel(SelRegion::Outline, (2, 0), (4, 2));
        assert_eq!(selection_text(&buf, &s, region), "pha one\nbeta two\ngamma");
        // The same span dragged backwards reads the same.
        let s = sel(SelRegion::Outline, (4, 2), (2, 0));
        assert_eq!(selection_text(&buf, &s, region), "pha one\nbeta two\ngamma");
        // A single-row span trims the padding after it.
        let s = sel(SelRegion::Outline, (0, 1), (11, 1));
        assert_eq!(selection_text(&buf, &s, region), "beta two");
    }

    #[test]
    fn text_is_clamped_to_the_region() {
        let buf = buffer_with(&["alpha one", "beta two"], 12);
        // The region is only the middle of the buffer.
        let region = Rect::new(2, 0, 6, 2);
        let s = sel(SelRegion::Outline, (0, 0), (11, 1));
        assert_eq!(selection_text(&buf, &s, region), "pha on\nta two");
    }

    #[test]
    fn covered_rows_and_contains_follow_the_segments() {
        let region = Rect::new(0, 0, 12, 4);
        // A drag from the middle of row 1 to row 3.
        let s = sel(SelRegion::Outline, (4, 1), (2, 3));
        assert_eq!(covered_rows(&s, region), vec![1, 2, 3]);
        // First row: only from the anchor column on.
        assert!(!contains(&s, region, 3, 1));
        assert!(contains(&s, region, 4, 1));
        assert!(contains(&s, region, 11, 1));
        // A middle row is covered edge to edge.
        assert!(contains(&s, region, 0, 2));
        assert!(contains(&s, region, 11, 2));
        // Last row: only up to the end column.
        assert!(contains(&s, region, 2, 3));
        assert!(!contains(&s, region, 3, 3));
        // Rows outside the span are never inside.
        assert!(!contains(&s, region, 5, 0));
        // A region smaller than the buffer clamps the
        // rows: the selection's tail row falls outside.
        let small = Rect::new(0, 0, 12, 2);
        assert_eq!(covered_rows(&s, small), vec![1]);
        assert!(!contains(&s, small, 5, 2));
    }

    #[test]
    fn paint_adds_reversed_to_covered_cells_only() {
        let mut buf = buffer_with(&["alpha", "beta"], 8);
        let region = Rect::new(0, 0, 8, 2);
        let s = sel(SelRegion::Outline, (1, 0), (2, 0));
        paint_selection(&mut buf, &s, region);
        assert!(buf[(1, 0)].modifier.contains(Modifier::REVERSED));
        assert!(buf[(2, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(0, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(3, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(1, 1)].modifier.contains(Modifier::REVERSED));
        // The text itself is untouched by the paint.
        assert_eq!(selection_text(&buf, &s, region), "lp");
    }
}

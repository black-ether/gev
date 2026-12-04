//! The Step 1 edit buffer: one section's lines (plus its
//! trailing blank gap), edited in place in the viewer.
//!
//! The buffer is line-space text paired with each line's own
//! on-disk ending (Policy B, Jojo 2026-12-04 — see
//! `rawfile`): untouched lines keep their exact endings, a
//! split keeps / takes endings by the rules on `split`, and
//! a join takes the lower line's ending. Columns are CHAR
//! indices into a line's text, never byte indices.
//!
//! This stage is the buffer and its rendering only: saving
//! is wired in a later stage (Ctrl+S is a deliberate no-op
//! until then), and the buffer renders with the at-open
//! highlight spans via `SpanProvider` — the seam Step 1.5
//! swaps for live re-highlighting. Span drift on edited
//! lines is accepted v1 behaviour.

use crate::highlight::{FileHighlights, LineSpan};
use crate::model::{self, Path, Row, RowKind};
use crate::rawfile::Ending;

/// One line of the edit buffer: its text (no terminator)
/// and the ending that follows it.
#[derive(Debug, Clone, PartialEq)]
pub struct BufLine {
    pub text: String,
    pub ending: Ending,
}

/// A confirmation the edit mode is waiting on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    /// Esc on a dirty buffer: discard the buffer and exit?
    Discard,
    /// The file changed on disk at save: reload (discard
    /// the buffer)? Used in Stage 3; defined now.
    Reload,
}

/// The status line shown while editing.
pub const EDIT_HINT: &str = "EDIT — Ctrl+S save · Esc exit";

/// The edit-mode state for one section.
#[derive(Debug, Clone)]
pub struct EditState {
    /// The section's chain-head index-path (the fold key).
    pub path: Path,
    /// 1-based file line where the buffer starts.
    pub start_line: usize,
    /// 1-based inclusive buffer range (section range plus
    /// trailing gap) in the coordinates of the file as
    /// loaded / last saved.
    pub orig_range: (usize, usize),
    pub lines: Vec<BufLine>,
    /// Buffer line index of the cursor.
    pub cursor_line: usize,
    /// Cursor column, as a CHAR index into the line's text.
    pub cursor_col: usize,
    pub dirty: bool,
    pub pending: Option<Pending>,
    /// The section node's display depth (for indent).
    pub depth: usize,
    /// The file's dominant ending, if it has one.
    pub dominant: Option<Ending>,
    /// The ending of the file line just above the buffer
    /// range (`None` when the buffer starts at line 1, or
    /// that line's ending — which may itself be `None` only
    /// for a one-line file, impossible above a buffer).
    pub above_ending: Option<Ending>,
}

impl EditState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        path: Path,
        start_line: usize,
        orig_range: (usize, usize),
        lines: Vec<BufLine>,
        cursor_line: usize,
        cursor_col: usize,
        depth: usize,
        dominant: Option<Ending>,
        above_ending: Option<Ending>,
    ) -> EditState {
        EditState {
            path,
            start_line,
            orig_range,
            lines,
            cursor_line,
            cursor_col,
            dirty: false,
            pending: None,
            depth,
            dominant,
            above_ending,
        }
    }

    fn char_len(&self, line: usize) -> usize {
        self.lines[line].text.chars().count()
    }

    /// The ending a new line created at buffer index `at`
    /// takes (Policy B): the file's dominant ending if any,
    /// else the ending of the line above the insertion point
    /// (the buffer line above, else `above_ending`) if real,
    /// else LF.
    fn new_ending_at(&self, at: usize) -> Ending {
        if let Some(dominant) = self.dominant {
            return dominant;
        }
        let above = if at > 0 {
            Some(self.lines[at - 1].ending)
        } else {
            self.above_ending
        };
        match above {
            Some(ending) if ending.is_real() => ending,
            _ => Ending::Lf,
        }
    }

    pub fn insert_char(&mut self, c: char) {
        let line = &mut self.lines[self.cursor_line];
        let byte = line
            .text
            .char_indices()
            .nth(self.cursor_col)
            .map(|(b, _)| b)
            .unwrap_or(line.text.len());
        line.text.insert(byte, c);
        self.cursor_col += 1;
        self.dirty = true;
    }

    /// Enter inside the buffer: split the cursor line at the
    /// cursor. Ending rules (Policy B): the head part keeps
    /// the line's ending E — if E is `None`, the head gets
    /// `new_ending()`; the tail part gets `None` if E was
    /// `None`, otherwise `new_ending()`.
    pub fn split(&mut self) {
        let at = self.cursor_line;
        let e = self.lines[at].ending;
        let new_ending = self.new_ending_at(at);
        let text = self.lines[at].text.clone();
        let byte = text
            .char_indices()
            .nth(self.cursor_col)
            .map(|(b, _)| b)
            .unwrap_or(text.len());
        let (head, tail) = (text[..byte].to_string(), text[byte..].to_string());
        let (head_ending, tail_ending) = match e {
            Ending::None => (new_ending, Ending::None),
            _ => (e, new_ending),
        };
        self.lines[at] = BufLine {
            text: head,
            ending: head_ending,
        };
        self.lines.insert(
            at + 1,
            BufLine {
                text: tail,
                ending: tail_ending,
            },
        );
        self.cursor_line += 1;
        self.cursor_col = 0;
        self.dirty = true;
    }

    pub fn backspace(&mut self) {
        if self.cursor_col > 0 {
            let line = &mut self.lines[self.cursor_line];
            let byte = line
                .text
                .char_indices()
                .nth(self.cursor_col - 1)
                .map(|(b, _)| b)
                .expect("cursor_col - 1 is a char index");
            line.text.remove(byte);
            self.cursor_col -= 1;
            self.dirty = true;
        } else if self.cursor_line > 0 {
            // Join onto the line above: the merged line's
            // ending is the LOWER line's ending.
            let lower = self.lines.remove(self.cursor_line);
            self.cursor_line -= 1;
            self.cursor_col = self.char_len(self.cursor_line);
            let upper = &mut self.lines[self.cursor_line];
            upper.text.push_str(&lower.text);
            upper.ending = lower.ending;
            self.dirty = true;
        }
    }

    pub fn delete_forward(&mut self) {
        if self.cursor_col < self.char_len(self.cursor_line) {
            let line = &mut self.lines[self.cursor_line];
            let byte = line
                .text
                .char_indices()
                .nth(self.cursor_col)
                .map(|(b, _)| b)
                .expect("cursor_col is a char index");
            line.text.remove(byte);
            self.dirty = true;
        } else if self.cursor_line + 1 < self.lines.len() {
            // Join the next line up: the merged line's
            // ending is the LOWER line's ending.
            let lower = self.lines.remove(self.cursor_line + 1);
            let cur = &mut self.lines[self.cursor_line];
            cur.text.push_str(&lower.text);
            cur.ending = lower.ending;
            self.dirty = true;
        }
    }

    pub fn move_left(&mut self) {
        self.cursor_col = self.cursor_col.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        let len = self.char_len(self.cursor_line);
        if self.cursor_col < len {
            self.cursor_col += 1;
        }
    }

    pub fn move_up(&mut self) {
        if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.cursor_col = self.cursor_col.min(self.char_len(self.cursor_line));
        }
    }

    pub fn move_down(&mut self) {
        if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.cursor_col = self.cursor_col.min(self.char_len(self.cursor_line));
        }
    }

    pub fn home(&mut self) {
        self.cursor_col = 0;
    }

    pub fn end(&mut self) {
        self.cursor_col = self.char_len(self.cursor_line);
    }

    /// One `Row` per buffer line: line number
    /// `start_line + index`, indent `"  ".repeat(depth - 1)`
    /// for index 0 (where the section's header text sits)
    /// and `"  ".repeat(depth)` for the rest (where its body
    /// lines sit).
    pub fn render_block(&self, width: usize, provider: &SpanProvider) -> Vec<Row> {
        self.lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let indent = if index == 0 {
                    "  ".repeat(self.depth.saturating_sub(1))
                } else {
                    "  ".repeat(self.depth)
                };
                let (text, spans) = model::render_text_row(
                    self.start_line + index,
                    width,
                    &indent,
                    &line.text,
                    provider.spans_for(index),
                );
                Row {
                    text,
                    kind: RowKind::Edit { index },
                    spans,
                }
            })
            .collect()
    }

    /// The display column of the buffer cursor within its
    /// rendered row: prefix chars + indent chars + the
    /// tab-expanded width of the buffer text before the
    /// cursor (tabs counted from the row's start, as the
    /// row renderer counts them).
    pub fn cursor_display_col(&self, width: usize) -> usize {
        let indent = if self.cursor_line == 0 {
            "  ".repeat(self.depth.saturating_sub(1))
        } else {
            "  ".repeat(self.depth)
        };
        let prefix = format!(
            "{:>width$}   | {indent}",
            self.start_line + self.cursor_line,
            width = width
        );
        let prefix_chars = prefix.chars().count();
        let before: String = self.lines[self.cursor_line]
            .text
            .chars()
            .take(self.cursor_col)
            .collect();
        prefix_chars + model::expand_tabs(&before, prefix_chars).chars().count()
    }
}

/// The buffer's highlight-span source: the at-open spans of
/// the file lines the buffer started from. This is the seam
/// Step 1.5 swaps for live re-highlighting.
pub struct SpanProvider<'a> {
    highlights: Option<&'a FileHighlights>,
    start_line: usize,
    orig_count: usize,
}

impl<'a> SpanProvider<'a> {
    pub fn new(
        highlights: Option<&'a FileHighlights>,
        start_line: usize,
        orig_count: usize,
    ) -> SpanProvider<'a> {
        SpanProvider {
            highlights,
            start_line,
            orig_count,
        }
    }

    /// The at-open spans of file line `start_line + index`
    /// for buffer lines that existed at open
    /// (`index < orig_count`); inserted lines beyond the
    /// original count have no spans.
    pub fn spans_for(&self, index: usize) -> &[LineSpan] {
        if index < self.orig_count {
            match self.highlights {
                Some(hl) => hl.line(self.start_line + index),
                None => &[],
            }
        } else {
            &[]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(texts: &[(&str, Ending)], dominant: Option<Ending>) -> EditState {
        EditState::new(
            vec![0],
            1,
            (1, texts.len()),
            texts
                .iter()
                .map(|(t, e)| BufLine {
                    text: t.to_string(),
                    ending: *e,
                })
                .collect(),
            0,
            0,
            1,
            dominant,
            None,
        )
    }

    fn endings(e: &EditState) -> Vec<Ending> {
        e.lines.iter().map(|l| l.ending).collect()
    }

    fn texts(e: &EditState) -> Vec<&str> {
        e.lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn insert_char_is_char_based_and_sets_dirty() {
        let mut e = buf(&[("héllo", Ending::Lf)], None);
        assert!(!e.dirty);
        e.cursor_col = 2;
        e.insert_char('X');
        assert_eq!(texts(&e), vec!["héXllo"]);
        assert_eq!(e.cursor_col, 3);
        assert!(e.dirty);
    }

    #[test]
    fn split_of_lf_line_in_crlf_dominant_buffer() {
        // Head keeps its own Lf; the new tail line takes
        // the file's dominant CrLf.
        let mut e = buf(
            &[("abcd", Ending::Lf), ("z", Ending::CrLf)],
            Some(Ending::CrLf),
        );
        e.cursor_col = 2;
        e.split();
        assert_eq!(texts(&e), vec!["ab", "cd", "z"]);
        assert_eq!(
            endings(&e),
            vec![Ending::Lf, Ending::CrLf, Ending::CrLf]
        );
        assert_eq!((e.cursor_line, e.cursor_col), (1, 0));
        assert!(e.dirty);
    }

    #[test]
    fn split_of_final_none_ending_line() {
        // Head gets the dominant ending; the tail keeps
        // None (it is still the file's unterminated last
        // line).
        let mut e = buf(
            &[("ab", Ending::CrLf), ("cd", Ending::None)],
            Some(Ending::CrLf),
        );
        e.cursor_line = 1;
        e.cursor_col = 1;
        e.split();
        assert_eq!(texts(&e), vec!["ab", "c", "d"]);
        assert_eq!(
            endings(&e),
            vec![Ending::CrLf, Ending::CrLf, Ending::None]
        );
    }

    #[test]
    fn split_without_dominant_falls_back_to_line_above() {
        let mut e = buf(
            &[("ab", Ending::Cr), ("cd", Ending::Lf)],
            None,
        );
        e.cursor_line = 1;
        e.cursor_col = 1;
        e.split();
        // No dominant: the tail takes the ending of the
        // line above the insertion point (Cr).
        assert_eq!(endings(&e), vec![Ending::Cr, Ending::Lf, Ending::Cr]);
    }

    #[test]
    fn backspace_join_takes_lower_lines_ending() {
        let mut e = buf(
            &[("ab", Ending::Lf), ("cd", Ending::CrLf)],
            None,
        );
        e.cursor_line = 1;
        e.cursor_col = 0;
        e.backspace();
        assert_eq!(texts(&e), vec!["abcd"]);
        assert_eq!(endings(&e), vec![Ending::CrLf]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 2));
        assert!(e.dirty);
    }

    #[test]
    fn delete_join_takes_lower_lines_ending() {
        let mut e = buf(
            &[("ab", Ending::CrLf), ("cd", Ending::None)],
            None,
        );
        e.cursor_col = 2;
        e.delete_forward();
        assert_eq!(texts(&e), vec!["abcd"]);
        assert_eq!(endings(&e), vec![Ending::None]);
        assert_eq!((e.cursor_line, e.cursor_col), (0, 2));
        assert!(e.dirty);
    }

    #[test]
    fn backspace_and_delete_within_line() {
        let mut e = buf(&[("abc", Ending::Lf)], None);
        e.cursor_col = 2;
        e.backspace();
        assert_eq!(texts(&e), vec!["ac"]);
        assert_eq!(e.cursor_col, 1);
        e.delete_forward();
        assert_eq!(texts(&e), vec!["a"]);
        // At the very start / end of the buffer both are
        // no-ops (no line above / below to join).
        e.cursor_col = 0;
        e.backspace();
        assert_eq!(texts(&e), vec!["a"]);
        e.cursor_col = 1;
        e.delete_forward();
        assert_eq!(texts(&e), vec!["a"]);
    }

    #[test]
    fn movement_clamps_within_buffer_and_line() {
        let mut e = buf(
            &[("abc", Ending::Lf), ("x", Ending::Lf), ("de", Ending::Lf)],
            None,
        );
        e.cursor_col = 3;
        e.move_right(); // no wrap across lines
        assert_eq!((e.cursor_line, e.cursor_col), (0, 3));
        e.move_down(); // column clamps to the shorter line
        assert_eq!((e.cursor_line, e.cursor_col), (1, 1));
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (2, 1));
        e.move_down(); // bottom of the buffer
        assert_eq!((e.cursor_line, e.cursor_col), (2, 1));
        e.end();
        assert_eq!(e.cursor_col, 2);
        e.move_up();
        assert_eq!((e.cursor_line, e.cursor_col), (1, 1));
        e.home();
        assert_eq!(e.cursor_col, 0);
        e.move_left(); // no wrap to the line above
        assert_eq!((e.cursor_line, e.cursor_col), (1, 0));
        e.move_up();
        e.move_up(); // top of the buffer
        assert_eq!(e.cursor_line, 0);
        assert!(!e.dirty, "movement alone never dirties");
    }

    #[test]
    fn render_block_numbers_and_indents_like_the_section() {
        let mut e = buf(
            &[("fn a() {", Ending::Lf), ("    x();", Ending::Lf)],
            None,
        );
        e.start_line = 10;
        e.depth = 2;
        let provider = SpanProvider::new(None, 10, 2);
        let rows = e.render_block(2, &provider);
        assert_eq!(rows.len(), 2);
        // Index 0 sits at the header's indent (depth - 1),
        // the rest at the body indent (depth).
        assert_eq!(rows[0].text, "10   |   fn a() {");
        // Indent (4) + the source line's own leading spaces (4).
        assert_eq!(rows[1].text, "11   |         x();");
        assert_eq!(rows[0].kind, RowKind::Edit { index: 0 });
        assert_eq!(rows[1].kind, RowKind::Edit { index: 1 });
        // Cursor display column: prefix (number, marker slot,
        // `|`, indent = 11 chars) + text before it.
        e.cursor_line = 1;
        e.cursor_col = 4;
        assert_eq!(e.cursor_display_col(2), 11 + 4);
    }
}

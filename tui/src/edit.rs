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
//! Saving lives in `app` (`Model::save_edit`: hash guard,
//! splice, in-place write, re-parse, save-and-stay). The
//! buffer renders through `SpanProvider` — the seam Step
//! 1.5 (Feature 1) filled with live re-highlighting: a
//! `LiveHighlights` splices the buffer into the model's
//! full line set, re-runs the whole-file highlight engine
//! over the spliced text (never the fragment alone), and
//! serves the buffer's spans sliced out by line offset,
//! refreshed on a debounce after the last edit.

use std::time::{Duration, Instant};

use crate::highlight::{self, FileHighlights, LineSpan};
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
    /// the buffer)?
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
    /// Bump count of text mutations (insert / split /
    /// backspace / delete that actually changed text).
    /// The live highlight provider keys its staleness off
    /// this: a version it has not refreshed for is stale.
    pub version: u64,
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
    /// Soft wrap (edit mode only): the layout the buffer
    /// was last rendered with — the gutter width and the
    /// terminal's column count (`0` = unknown, wrapping
    /// disabled and ↑/↓ keep their logical-line meaning).
    /// Set by the app on every rebuild (`set_layout`), it
    /// drives display-row ↑/↓ movement and the cursor's
    /// display mapping, so movement, rendering and the
    /// cursor always share one segmentation.
    layout_gutter: usize,
    layout_term: usize,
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
            version: 0,
            pending: None,
            depth,
            dominant,
            above_ending,
            layout_gutter: 0,
            layout_term: 0,
        }
    }

    /// Record the layout the app is about to render with:
    /// the gutter (line-number column) width and the
    /// terminal's width in columns (`0` = unknown, which
    /// disables wrapping). Called on every rebuild.
    pub fn set_layout(&mut self, gutter: usize, term_cols: usize) {
        self.layout_gutter = gutter;
        self.layout_term = term_cols;
    }

    /// The buffer's line count at entry (its original
    /// range, trailing gap included).
    pub fn orig_line_count(&self) -> usize {
        self.orig_range.1 + 1 - self.orig_range.0
    }

    /// Step 1.5 live renumbering: the live delta — how
    /// many lines the buffer has gained (positive) or
    /// lost (negative) since entry. Rows below the buffer
    /// display their numbers shifted by this amount while
    /// the edit session is open; stored ranges stay
    /// pre-edit until the save re-parse.
    pub fn delta(&self) -> isize {
        self.lines.len() as isize - self.orig_line_count() as isize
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
        self.version += 1;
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
        self.version += 1;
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
            self.version += 1;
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
            self.version += 1;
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
            self.version += 1;
        } else if self.cursor_line + 1 < self.lines.len() {
            // Join the next line up: the merged line's
            // ending is the LOWER line's ending.
            let lower = self.lines.remove(self.cursor_line + 1);
            let cur = &mut self.lines[self.cursor_line];
            cur.text.push_str(&lower.text);
            cur.ending = lower.ending;
            self.dirty = true;
            self.version += 1;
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

    /// ↑: move one DISPLAY row up — to the previous wrap
    /// segment of the cursor's line, or to the last segment
    /// of the line above — preserving the goal display
    /// column (the cursor's offset within its segment,
    /// clamped by a shorter target segment). With no wrap layout (the
    /// terminal width is unknown), or when nothing wraps,
    /// the segments are the lines themselves and this is
    /// exactly the logical-line move it always was.
    pub fn move_up(&mut self) {
        self.move_display_row(-1);
    }

    /// ↓: one display row down, as `move_up`.
    pub fn move_down(&mut self) {
        self.move_display_row(1);
    }

    fn move_display_row(&mut self, dir: isize) {
        // Locate the cursor's display row within the whole
        // buffer block, and the block's display-row count.
        let gutter = self.layout_gutter;
        let mut cursor_row = 0usize;
        let mut total_rows = 0usize;
        for i in 0..self.lines.len() {
            let n = self.line_segments(i, gutter).len();
            if i == self.cursor_line {
                cursor_row = total_rows + self.cursor_segment(gutter).0;
            }
            total_rows += n;
        }
        let target = cursor_row as isize + dir;
        if target < 0 || target >= total_rows as isize {
            return; // top / bottom display row: no move
        }
        let target = target as usize;
        // The goal display column for this move is the
        // cursor's offset within its current segment: the
        // target segment is entered at the same offset,
        // clamped to the segment's length when it is
        // shorter (the clamp then re-aims the next move,
        // exactly as the logical-line move clamps the
        // column at a shorter line — the behaviour the
        // pre-wrap movement tests pin).
        let goal = self.cursor_segment(gutter).1;
        // Resolve the target display row back to a buffer
        // (line, segment), then to a char column: the
        // segment's start plus the goal, clamped to the
        // segment (a shorter segment or line end clamps;
        // the goal itself survives for the next move).
        let mut acc = 0usize;
        for i in 0..self.lines.len() {
            let segments = self.line_segments(i, gutter);
            if target < acc + segments.len() {
                let (start, end) = segments[target - acc];
                let pos = (start + goal).min(end.max(start));
                // A non-final segment's end is the next
                // segment's start: aiming at the goal on a
                // full segment may land exactly there, which
                // is the same char boundary.
                let pos = pos.min(self.expanded_len(i, gutter));
                self.cursor_line = i;
                self.cursor_col = expanded_pos_to_char(
                    &self.lines[i].text,
                    self.prefix_chars(i, gutter),
                    pos,
                );
                return;
            }
            acc += segments.len();
        }
    }

    pub fn home(&mut self) {
        self.cursor_col = 0;
    }

    pub fn end(&mut self) {
        self.cursor_col = self.char_len(self.cursor_line);
    }

    /// The indent a buffer line renders with:
    /// `"  ".repeat(depth - 1)` for index 0 (where the
    /// section's header text sits) and `"  ".repeat(depth)`
    /// for the rest (where its body lines sit).
    fn indent_for(&self, index: usize) -> String {
        if index == 0 {
            "  ".repeat(self.depth.saturating_sub(1))
        } else {
            "  ".repeat(self.depth)
        }
    }

    /// The character count of a buffer line's rendered
    /// prefix (line number in the gutter column, marker
    /// slot, ` | `, indent) — the column its text starts
    /// at, and where tab expansion starts counting.
    fn prefix_chars(&self, index: usize, width: usize) -> usize {
        format!(
            "{:>width$}   | {}",
            self.start_line + index,
            self.indent_for(index),
            width = width
        )
        .chars()
        .count()
    }

    /// The text width available to a buffer line under the
    /// recorded layout: the terminal width minus its
    /// prefix. `None` when wrapping is disabled (terminal
    /// width unknown, or no room at all) — the line then
    /// renders as a single segment, as before this feature.
    fn avail_for(&self, index: usize, width: usize) -> Option<usize> {
        if self.layout_term == 0 {
            return None;
        }
        self.layout_term
            .checked_sub(self.prefix_chars(index, width))
            .filter(|avail| *avail > 0)
    }

    /// The tab-expanded display length of a buffer line
    /// (tabs counted from its row's start, as the renderer
    /// counts them).
    fn expanded_len(&self, index: usize, width: usize) -> usize {
        model::expand_tabs(
            &self.lines[index].text,
            self.prefix_chars(index, width),
        )
        .chars()
        .count()
    }

    /// A buffer line's wrap segmentation under the recorded
    /// layout: `[start, end)` ranges over its tab-expanded
    /// text (`model::wrap_ranges` — the same segmentation
    /// the renderer slices with). One segment covering the
    /// whole line when wrapping is disabled for it.
    fn line_segments(&self, index: usize, width: usize) -> Vec<(usize, usize)> {
        let len = self.expanded_len(index, width);
        match self.avail_for(index, width) {
            Some(avail) => model::wrap_ranges(len, avail),
            None => vec![(0, len)],
        }
    }

    /// The cursor's position within its line's wrap
    /// segmentation: `(segment index, offset within the
    /// segment)` in expanded display columns. The mapping
    /// goes through the same tab expansion the renderer
    /// uses. A cursor at the very end of a line whose
    /// expanded length is an exact multiple of the segment
    /// width stays on the last segment (offset = its full
    /// width) instead of pointing at a segment that does
    /// not exist.
    fn cursor_segment(&self, width: usize) -> (usize, usize) {
        let index = self.cursor_line;
        let prefix = self.prefix_chars(index, width);
        let before: String = self.lines[index]
            .text
            .chars()
            .take(self.cursor_col)
            .collect();
        let pos = model::expand_tabs(&before, prefix).chars().count();
        let segments = self.line_segments(index, width);
        if pos == self.expanded_len(index, width) && pos > 0 {
            let last = segments.len() - 1;
            return (last, pos - segments[last].0);
        }
        for (i, &(start, end)) in segments.iter().enumerate() {
            if pos < end || i == segments.len() - 1 {
                return (i, pos - start);
            }
        }
        unreachable!("segments cover the whole line")
    }

    /// One `Row` per buffer line — or, with soft wrap, one
    /// row per wrap SEGMENT of it: a line wider than the
    /// space the layout leaves for its text breaks into
    /// continuation rows (blank gutter, text continuing at
    /// the same left column; see
    /// `model::render_text_row_segments`). Every segment
    /// row carries the line's `RowKind::Edit` index, so the
    /// block's rows are the buffer's display rows in order.
    /// Display-only: the buffer lines themselves never
    /// change, and a save writes them byte-exact.
    pub fn render_block(&self, width: usize, provider: &SpanProvider) -> Vec<Row> {
        let mut rows = Vec::with_capacity(self.lines.len());
        for (index, line) in self.lines.iter().enumerate() {
            let segments = model::render_text_row_segments(
                self.start_line + index,
                width,
                &self.indent_for(index),
                &line.text,
                provider.spans_for(index),
                self.layout_term,
            );
            rows.extend(segments.into_iter().map(|(text, spans)| Row {
                text,
                kind: RowKind::Edit { index },
                spans,
            }));
        }
        rows
    }

    /// The buffer cursor's display position within the
    /// rendered block: `(display-row offset within the
    /// block, display column within that row)`. The row
    /// offset counts wrap segments, so the app can place
    /// both the selection and the terminal cursor on the
    /// segment row the cursor actually sits on — the
    /// cursor is always on a rendered row, however long
    /// its line is.
    pub fn cursor_display_pos(&self, width: usize) -> (usize, usize) {
        let mut row = 0usize;
        for i in 0..self.cursor_line {
            row += self.line_segments(i, width).len();
        }
        let (segment, offset) = self.cursor_segment(width);
        (
            row + segment,
            self.prefix_chars(self.cursor_line, width) + offset,
        )
    }

    /// The display column of the buffer cursor within its
    /// rendered (segment) row: prefix chars + the cursor's
    /// offset within its wrap segment, the tab-expanded
    /// width of the buffer text before the cursor within
    /// the segment (tabs counted from the row's start, as
    /// the row renderer counts them).
    pub fn cursor_display_col(&self, width: usize) -> usize {
        self.cursor_display_pos(width).1
    }
}

/// The char index in `text` whose tab-expanded position
/// (tabs counted from display column `start_col`, as the
/// renderer counts them) is `pos`: the char boundary at
/// exactly `pos` when one exists; a `pos` inside a tab's
/// expansion lands just past the tab; a `pos` past the end
/// clamps to the line's char length. The inverse of the
/// expansion `EditState::cursor_segment` maps through.
fn expanded_pos_to_char(text: &str, start_col: usize, pos: usize) -> usize {
    let mut col = start_col;
    let mut expanded = 0usize;
    for (i, ch) in text.chars().enumerate() {
        if expanded >= pos {
            return i;
        }
        let w = if ch == '\t' { 8 - (col % 8) } else { 1 };
        expanded += w;
        col += w;
        if expanded >= pos {
            return i + 1;
        }
    }
    text.chars().count()
}

/// How long after the last edit the live provider waits
/// before re-highlighting (Step 1.5, decision 6: whole-file
/// parses here measure ~13 ms p95, so a short idle debounce
/// keeps keystrokes free of highlight work while colour
/// settles almost immediately after typing stops).
pub const REHIGHLIGHT_DEBOUNCE: Duration = Duration::from_millis(125);

/// The live highlight state for one edit session (Step 1.5
/// Feature 1). Owns the baseline the buffer splices into —
/// the model's full in-memory line set as of edit entry /
/// last save — plus the spans of the most recent whole-file
/// highlight of the spliced text, sliced to the buffer's
/// lines. Before the first refresh the cache is the at-open
/// spans, exactly what Step 1 rendered, so entering edit
/// mode changes nothing visually until an edit lands.
#[derive(Debug, Clone)]
pub struct LiveHighlights {
    /// The file's language id (the highlight engine's key).
    lang: String,
    /// The model's full line set at edit entry / last save:
    /// the text the buffer's range is spliced into.
    file_lines: Vec<String>,
    /// 1-based file line where the buffer starts.
    start_line: usize,
    /// The buffer's range in `file_lines` coordinates
    /// (1-based inclusive), as of the baseline.
    orig_range: (usize, usize),
    /// Spans per buffer line, from the last refresh (or the
    /// at-open spans before it). Indexed by buffer index.
    cached: Vec<Vec<LineSpan>>,
    /// The buffer version `cached` was computed for.
    synced_version: u64,
    /// The newest buffer version `observe_version` has
    /// seen (so rebuilds that carry no new edit — cursor
    /// moves, resizes — never restart the debounce clock).
    seen_version: u64,
    /// An edit has landed that `cached` does not reflect.
    stale: bool,
    /// When the most recent unrefreshed edit landed (the
    /// debounce clock).
    last_edit: Option<Instant>,
}

impl LiveHighlights {
    pub fn new(
        lang: String,
        file_lines: Vec<String>,
        highlights: Option<&FileHighlights>,
        start_line: usize,
        orig_range: (usize, usize),
    ) -> LiveHighlights {
        let orig_count = orig_range.1 + 1 - orig_range.0;
        let cached: Vec<Vec<LineSpan>> = (0..orig_count)
            .map(|i| match highlights {
                Some(hl) => hl.line(start_line + i).to_vec(),
                None => Vec::new(),
            })
            .collect();
        LiveHighlights {
            lang,
            file_lines,
            start_line,
            orig_range,
            cached,
            synced_version: 0,
            seen_version: 0,
            stale: false,
            last_edit: None,
        }
    }

    /// Adopt a new baseline after a save (which re-parsed
    /// and rebuilt the model): the provider now splices
    /// into the new file state and serves its at-open spans
    /// until the next edit.
    pub fn rebaseline(
        &mut self,
        lang: String,
        file_lines: Vec<String>,
        highlights: Option<&FileHighlights>,
        start_line: usize,
        orig_range: (usize, usize),
    ) {
        *self = LiveHighlights::new(lang, file_lines, highlights, start_line, orig_range);
    }

    /// Note the buffer's current version: if it differs
    /// from the version the cache was computed for, the
    /// provider is stale and the debounce clock (re)starts
    /// at `now`. Called on every rebuild; a no-op when the
    /// version has not moved (cursor moves never stale it).
    pub fn observe_version(&mut self, version: u64, now: Instant) {
        if version == self.seen_version {
            return;
        }
        self.seen_version = version;
        if version != self.synced_version {
            // A new edit: mark stale and (re)start the
            // debounce clock — every further edit pushes
            // the deadline out by a full interval.
            self.stale = true;
            self.last_edit = Some(now);
        }
    }

    pub fn is_stale(&self) -> bool {
        self.stale
    }

    /// The remaining wait before a refresh is due, when one
    /// is pending (`None` when the cache is current). The
    /// event loop polls with this as its timeout.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        if !self.stale {
            return None;
        }
        let since = self.last_edit.unwrap_or(now);
        Some(REHIGHLIGHT_DEBOUNCE.saturating_sub(now.duration_since(since)))
    }

    /// Whether the debounce interval has elapsed since the
    /// last edit.
    pub fn due(&self, now: Instant) -> bool {
        self.wait(now) == Some(Duration::ZERO)
    }

    /// Re-highlight: splice `buffer_texts` into the full
    /// baseline line set, run the existing highlight engine
    /// over the WHOLE spliced text, and cache the buffer's
    /// slice of the result by line offset. A fragment-only
    /// highlight is never attempted — the fragment is not a
    /// valid file and context-dependent captures (an
    /// unterminated string or comment opened on one line
    /// colouring the next) would be wrong.
    ///
    /// Degradation: when the engine returns `None` — a
    /// language with no grammar (powershell / profile /
    /// markdown / unknown), or any parse/query failure —
    /// the previous spans are kept (resized to the buffer's
    /// current line count, new lines plain) and editing
    /// continues untouched.
    pub fn refresh(&mut self, buffer_texts: &[String], version: u64) {
        let mut full: Vec<String> =
            Vec::with_capacity(self.file_lines.len() + buffer_texts.len());
        full.extend_from_slice(&self.file_lines[..self.start_line - 1]);
        full.extend_from_slice(buffer_texts);
        let tail_start = self.orig_range.1.min(self.file_lines.len());
        full.extend_from_slice(&self.file_lines[tail_start..]);
        match highlight::highlight(&self.lang, &full) {
            Some(hl) => {
                let start = self.start_line - 1;
                self.cached = (0..buffer_texts.len())
                    .map(|i| hl.lines.get(start + i).cloned().unwrap_or_default())
                    .collect();
            }
            None => {
                self.cached.resize(buffer_texts.len(), Vec::new());
            }
        }
        self.synced_version = version;
        self.seen_version = version;
        self.stale = false;
        self.last_edit = None;
    }

    /// The cached spans of buffer line `index` (empty when
    /// the line carries no styling or is out of range).
    pub fn spans_for(&self, index: usize) -> &[LineSpan] {
        self.cached.get(index).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// The buffer's highlight-span source. Two modes behind
/// the one seam: the original static source (the at-open
/// spans of the lines the buffer started from — used when
/// no live session is attached, e.g. in unit tests) and
/// the Step 1.5 live source (`LiveHighlights`).
pub enum SpanProvider<'a> {
    Static {
        highlights: Option<&'a FileHighlights>,
        start_line: usize,
        orig_count: usize,
    },
    Live(&'a LiveHighlights),
}

impl<'a> SpanProvider<'a> {
    pub fn new(
        highlights: Option<&'a FileHighlights>,
        start_line: usize,
        orig_count: usize,
    ) -> SpanProvider<'a> {
        SpanProvider::Static {
            highlights,
            start_line,
            orig_count,
        }
    }

    pub fn live(live: &'a LiveHighlights) -> SpanProvider<'a> {
        SpanProvider::Live(live)
    }

    pub fn spans_for(&self, index: usize) -> &[LineSpan] {
        match self {
            SpanProvider::Static {
                highlights,
                start_line,
                orig_count,
            } => {
                if index < *orig_count {
                    match highlights {
                        Some(hl) => hl.line(start_line + index),
                        None => &[],
                    }
                } else {
                    &[]
                }
            }
            SpanProvider::Live(live) => live.spans_for(index),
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
    fn delta_tracks_splits_and_joins_against_the_original_count() {
        // Step 1.5: delta = current buffer lines − the
        // original range's line count (trailing gap
        // included in both).
        let mut e = buf(
            &[("ab", Ending::Lf), ("cd", Ending::Lf), ("", Ending::Lf)],
            None,
        );
        assert_eq!(e.orig_line_count(), 3);
        assert_eq!(e.delta(), 0);
        e.split();
        assert_eq!(e.delta(), 1);
        e.split();
        assert_eq!(e.delta(), 2);
        // Join back down through zero into negative.
        e.cursor_col = 0;
        e.backspace();
        assert_eq!(e.delta(), 1);
        e.backspace();
        assert_eq!(e.delta(), 0);
        e.cursor_line = 1;
        e.cursor_col = 0;
        e.backspace();
        assert_eq!(e.delta(), -1);
        // Pure text edits do not move the delta.
        e.insert_char('x');
        assert_eq!(e.delta(), -1);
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

    // ----- Soft wrap (edit mode only) -----

    /// A depth-0 buffer (every line's prefix is the same:
    /// gutter 1 + 5 = 6 chars) laid out at `term` columns,
    /// so the available text width is `term - 6`.
    fn wrap_buf(texts: &[&str], term: usize) -> EditState {
        let mut e = EditState::new(
            vec![],
            1,
            (1, texts.len()),
            texts
                .iter()
                .map(|t| BufLine {
                    text: t.to_string(),
                    ending: Ending::Lf,
                })
                .collect(),
            0,
            0,
            0,
            None,
            None,
        );
        e.set_layout(1, term);
        e
    }

    fn wrap_rows(e: &EditState) -> Vec<Row> {
        let provider = SpanProvider::new(None, 1, e.lines.len());
        e.render_block(1, &provider)
    }

    #[test]
    fn wrap_exact_width_does_not_wrap() {
        // Available width 10 (term 16 − prefix 6); a line
        // exactly 10 wide stays one row.
        let e = wrap_buf(&["0123456789"], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "1   | 0123456789");
    }

    #[test]
    fn wrap_width_plus_one_wraps_onto_a_blank_gutter_row() {
        let e = wrap_buf(&["0123456789X"], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].text, "1   | 0123456789");
        // Continuation: blank gutter (no number, no marker),
        // text at the same left column as the first segment.
        assert_eq!(rows[1].text, "      X");
        assert_eq!(rows[1].kind, RowKind::Edit { index: 0 });
    }

    #[test]
    fn wrap_long_unbroken_token_breaks_mid_word() {
        // A 25-char token with no spaces: 10 + 10 + 5,
        // broken mid-word — the segments reassemble into
        // the original line exactly.
        let line = "abcdefghijklmnopqrstuvwxy";
        let e = wrap_buf(&[line], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 3);
        let joined: String = rows
            .iter()
            .map(|r| r.text[6..].to_string())
            .collect::<Vec<_>>()
            .concat();
        assert_eq!(joined, line);
        assert_eq!(rows[2].text, "      uvwxy");
        // Display-only: the buffer line itself is untouched.
        assert_eq!(e.lines[0].text, line);
    }

    #[test]
    fn wrap_empty_line_is_one_segment() {
        let e = wrap_buf(&[""], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "1   | ");
    }

    #[test]
    fn wrap_tabbed_line_wraps_on_its_expanded_width() {
        // The tab starts at display column 6, so it expands
        // to 2 spaces (next 8-stop is 8): expanded width is
        // 2 + 8 = 10 — exactly the available width, no wrap.
        let e = wrap_buf(&["\t12345678"], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "1   |   12345678");
        // One more char: expanded width 11 wraps, and the
        // last segment is just that char.
        let e = wrap_buf(&["\t123456789"], 16);
        let rows = wrap_rows(&e);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].text, "      9");
    }

    #[test]
    fn wrap_cursor_mapping_round_trips_including_the_very_end() {
        let line = "abcdefghijklmnopqrstuvwxy"; // 25 chars, segments 10/10/5
        let mut e = wrap_buf(&[line], 16);
        for col in 0..=25usize {
            e.cursor_col = col;
            let (row, display_col) = e.cursor_display_pos(1);
            let (segment, offset) = e.cursor_segment(1);
            assert_eq!(row, segment, "col {col}: block row is the segment");
            assert_eq!(display_col, 6 + offset, "col {col}");
            // Round-trip: the display position maps back to
            // exactly the char column it came from.
            let segments = e.line_segments(0, 1);
            let back = expanded_pos_to_char(line, 6, segments[segment].0 + offset);
            assert_eq!(back, col, "col {col} round-trips");
        }
        // The very end of the line: last segment, offset 5.
        e.cursor_col = 25;
        assert_eq!(e.cursor_display_pos(1), (2, 6 + 5));
        // A segment boundary: col 10 is the START of
        // segment 1, not the end of segment 0.
        e.cursor_col = 10;
        assert_eq!(e.cursor_display_pos(1), (1, 6));
        // End of a line whose length is an exact multiple
        // of the width stays on the last segment.
        let mut e = wrap_buf(&["01234567890123456789"], 16);
        e.cursor_col = 20;
        assert_eq!(e.cursor_display_pos(1), (1, 6 + 10));
    }

    #[test]
    fn wrap_up_down_move_by_display_rows_with_goal_column() {
        let mut e = wrap_buf(
            &["abcdefghijklmnopqrstuvwxy", "ab", "ABCDEFGHIJKLMNOPQRSTUVWXY"],
            16,
        );
        // Within the wrapped line: ↓ steps segment to
        // segment at the same segment offset (the goal).
        e.cursor_col = 7;
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 17));
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 25)); // last segment clamps at its end
        // Between lines: ↓ from the last segment lands on
        // the next line's first segment; the short line
        // clamps the column (and re-aims the goal, as the
        // logical move always has).
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (1, 2));
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (2, 2));
        // ↑ retraces display rows: last segment of the line
        // above, at the current offset.
        e.cursor_line = 1;
        e.cursor_col = 2;
        e.move_up();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 22));
        // Top and bottom display rows are hard stops.
        e.cursor_line = 0;
        e.cursor_col = 0;
        e.move_up();
        assert_eq!((e.cursor_line, e.cursor_col), (0, 0));
        e.cursor_line = 2;
        e.cursor_col = 25;
        e.move_down();
        assert_eq!((e.cursor_line, e.cursor_col), (2, 25));
        assert!(!e.dirty, "movement alone never dirties");
    }

    #[test]
    fn wrap_highlight_spans_slice_across_the_wrap_boundary() {
        // A 30-char string literal wraps 10/10/10; the
        // String span must be sliced at the boundaries and
        // continue, rebased, on every segment row.
        let line = "\"aaaaaaaaaaaaaaaaaaaaaaaaaaaa\"";
        assert_eq!(line.chars().count(), 30);
        let e = wrap_buf(&[line], 16);
        let hl = highlight::highlight("rust", &[line.to_string()])
            .expect("rust highlights");
        let provider = SpanProvider::new(Some(&hl), 1, 1);
        let rows = e.render_block(1, &provider);
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert!(
                row.spans
                    .iter()
                    .any(|&(s, en, g)| g == Group::String && s == 6 && en == 16),
                "segment row carries the String span across its full text: {:?}",
                row.spans
            );
        }
    }

    // ----- Step 1.5 Feature 1: the live span provider -----

    use crate::highlight::Group;

    fn live_for(lang: &str, src: &str, range: (usize, usize)) -> LiveHighlights {
        let file_lines: Vec<String> = src.lines().map(str::to_string).collect();
        let hl = highlight::highlight(lang, &file_lines);
        LiveHighlights::new(
            lang.to_string(),
            file_lines,
            hl.as_ref(),
            range.0,
            range,
        )
    }

    #[test]
    fn live_spans_equal_engine_output_for_the_spliced_full_text() {
        // The buffer covers lines 2-3 of a 4-line file; the
        // provider must serve exactly what the highlight
        // engine produces for the spliced WHOLE text,
        // sliced by line offset — asserted against the
        // engine run directly on the expected splice.
        let src = "fn a() {\n    let s = \"hi\";\n    s\n}\n";
        let mut live = live_for("rust", src, (2, 3));
        let edited: Vec<String> = vec![
            "    let s = \"bye\";".to_string(),
            "    s.len()".to_string(),
        ];
        live.observe_version(1, Instant::now());
        assert!(live.is_stale());
        live.refresh(&edited, 1);
        let spliced: Vec<String> = vec![
            "fn a() {".to_string(),
            edited[0].clone(),
            edited[1].clone(),
            "}".to_string(),
        ];
        let engine = highlight::highlight("rust", &spliced).expect("rust highlights");
        for i in 0..edited.len() {
            assert_eq!(
                live.spans_for(i),
                engine.line(2 + i),
                "buffer line {i} spans must be the engine's, sliced by offset"
            );
        }
        // And they are not the stale at-open spans: the new
        // string literal is styled String on buffer line 0.
        assert!(live
            .spans_for(0)
            .iter()
            .any(|&(_, _, g)| g == Group::String));
    }

    #[test]
    fn live_edit_on_one_line_recolours_a_different_buffer_line() {
        // Whole-text context flows: opening a block
        // comment on buffer line 0 recolours buffer line 1
        // (a plain code line at open, its text untouched)
        // as comment.
        // A fragment-only or per-line highlight could never
        // produce this.
        let src = "fn a() {\n    x();\n    y();\n}\n";
        let mut live = live_for("rust", src, (1, 4));
        assert!(!live
            .spans_for(1)
            .iter()
            .any(|&(_, _, g)| g == Group::Comment));
        // The comment is opened on line 0 and closed on
        // the last line; lines 1-2 keep their exact text —
        // only the whole-file context changed. (An
        // UNTERMINATED block comment is an ERROR node in
        // the Rust grammar, not a comment capture, so the
        // closing line is part of the fixture.)
        let edited: Vec<String> = vec![
            "/* fn a() {".to_string(),
            "    x();".to_string(),
            "    y();".to_string(),
            "} */".to_string(),
        ];
        live.refresh(&edited, 1);
        let engine = highlight::highlight("rust", &edited).expect("rust highlights");
        for i in 0..edited.len() {
            assert_eq!(live.spans_for(i), engine.line(1 + i));
        }
        assert!(
            live.spans_for(1)
                .iter()
                .any(|&(_, _, g)| g == Group::Comment),
            "line 1 recoloured as comment by line 0's edit: {:?}",
            live.spans_for(1)
        );
    }

    #[test]
    fn live_debounce_state_marks_and_clears() {
        let src = "fn a() {}\n";
        let mut live = live_for("rust", src, (1, 1));
        let t0 = Instant::now();
        assert!(!live.is_stale());
        assert_eq!(live.wait(t0), None);
        // An edit marks the provider stale and starts the
        // debounce clock.
        live.observe_version(1, t0);
        assert!(live.is_stale());
        assert!(!live.due(t0));
        assert!(!live.due(t0 + REHIGHLIGHT_DEBOUNCE / 2));
        assert!(live.due(t0 + REHIGHLIGHT_DEBOUNCE));
        // A rebuild carrying no new version does NOT push
        // the deadline out; a further edit does.
        live.observe_version(1, t0 + REHIGHLIGHT_DEBOUNCE / 2);
        assert!(live.due(t0 + REHIGHLIGHT_DEBOUNCE));
        live.observe_version(2, t0 + REHIGHLIGHT_DEBOUNCE / 2);
        assert!(!live.due(t0 + REHIGHLIGHT_DEBOUNCE));
        assert!(live.due(t0 + REHIGHLIGHT_DEBOUNCE / 2 + REHIGHLIGHT_DEBOUNCE));
        // Refresh clears the stale state.
        live.refresh(&["fn a() {}".to_string()], 2);
        assert!(!live.is_stale());
        assert_eq!(live.wait(Instant::now()), None);
    }

    #[test]
    fn live_no_grammar_language_stays_unspanned_and_never_fails() {
        // PowerShell has no grammar: the engine returns
        // None, the provider keeps plain spans, and the
        // refresh still clears staleness (editing is never
        // disturbed).
        let src = "function Get-X {\n    1\n}\n";
        let mut live = live_for("powershell", src, (1, 3));
        live.observe_version(1, Instant::now());
        live.refresh(
            &[
                "function Get-Y {".to_string(),
                "    1".to_string(),
                "}".to_string(),
                "# extra".to_string(),
            ],
            1,
        );
        assert!(!live.is_stale());
        for i in 0..4 {
            assert!(live.spans_for(i).is_empty(), "line {i} unspanned");
        }
    }

    #[test]
    fn live_rebaseline_after_save_serves_the_new_files_spans() {
        let src = "fn a() {\n    x();\n}\n";
        let mut live = live_for("rust", src, (1, 3));
        live.refresh(
            &["fn a() {".into(), "    \"str\";".into(), "}".into()],
            7,
        );
        // The save adopted a new file state; the provider's
        // baseline is that state now (its at-open spans,
        // nothing stale).
        let new_src = "fn b() {\n    \"str\";\n}\n";
        let new_lines: Vec<String> = new_src.lines().map(str::to_string).collect();
        let new_hl = highlight::highlight("rust", &new_lines);
        live.rebaseline("rust".to_string(), new_lines, new_hl.as_ref(), 1, (1, 3));
        assert!(!live.is_stale());
        assert_eq!(live.spans_for(1), new_hl.as_ref().unwrap().line(2));
    }
}

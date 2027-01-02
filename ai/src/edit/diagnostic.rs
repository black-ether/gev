//! Bounded failure evidence. The approximate search never supplies edit spans.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::path::Path;
use std::{borrow::Cow, ops::Range};

use super::{Failure, MATCH_LIMIT};

pub(super) const LIMIT: usize = 4096;
const NO_WRITE: &str = " Nothing written to the target.";
const REREAD: &str = "Reread the relevant part of the file and copy the exact text into old.";
const ANCHORS: usize = 8;
const CANDIDATES: usize = 64;
const SCORE_LINES: usize = 64;
const SCORE_BYTES: usize = 16 * 1024;
const FOLD_LINE_BYTES: usize = 8 * 1024;
const ANCHOR_BYTES: usize = 512;
const EXCERPT_BYTES: usize = 240;
const BLOCK_LINES: usize = 40;

pub(crate) fn refusal(reason: &str) -> String {
    let allowance = LIMIT - NO_WRITE.len();
    let mut message = String::new();
    if reason.len() > allowance {
        message.push_str(prefix(reason, allowance - "…".len()));
        message.push('…');
    } else {
        message.push_str(reason);
    }
    message.push_str(NO_WRITE);
    message
}

pub(super) fn file_refusal(path: &Path, reason: &str) -> String {
    refusal(&format!("{} {reason}", display_path(path)))
}

pub(super) fn validation(
    path: &Path,
    file: &str,
    olds: &[Cow<'_, str>],
    failures: &[Option<Failure>],
) -> String {
    let mut summary = format!("Edit refused for {}.{NO_WRITE}\n", display_path(path));
    let mut locations = BTreeMap::new();
    for failure in failures.iter().flatten() {
        match failure {
            Failure::Overlap(_, span) => {
                locations.insert(span.start, 0);
                locations.insert(span.end - 1, 0);
            }
            Failure::Ambiguous(hits) => locations.extend(hits.iter().map(|&hit| (hit, 0))),
            _ => {}
        }
    }
    let mut line = 1;
    let mut start = 0;
    for (&offset, number) in &mut locations {
        line += file.as_bytes()[start..offset]
            .iter()
            .filter(|&&b| b == b'\n')
            .count();
        *number = line;
        start = offset;
    }

    let mut miss = None;
    let mut extra_locations = String::new();
    for (index, failure) in failures.iter().enumerate() {
        let Some(failure) = failure else { continue };
        if !matches!(failure, Failure::Missing) {
            let _ = write!(summary, "edits[{index}] ");
        }
        match failure {
            Failure::Missing => {
                miss.get_or_insert(index);
                let _ = write!(summary, "Edit {}: not found.", index + 1);
            }
            Failure::Empty => summary.push_str("has empty old. Anchor it on surrounding text."),
            Failure::Bom => summary.push_str("starts old with a BOM. Omit the leading BOM."),
            Failure::NoOp => summary.push_str("old and new are identical with normalized endings."),
            Failure::Overlap(other, overlap) => {
                let first = locations[&overlap.start];
                let last = locations[&(overlap.end - 1)];
                let _ = write!(summary, "overlaps edits[{other}] at ");
                if first == last {
                    let _ = write!(summary, "line {first}.");
                } else {
                    let _ = write!(summary, "lines {first}–{last}.");
                }
            }
            Failure::Ambiguous(hits) => {
                let count = hits.len();
                let qualifier = if count == MATCH_LIMIT {
                    "at least "
                } else {
                    ""
                };
                let _ = write!(
                    summary,
                    "matches {qualifier}{count} times (first at line {}).",
                    locations[&hits[0]]
                );
                let _ = write!(
                    extra_locations,
                    "edits[{index}] match lines: {}",
                    locations[&hits[0]]
                );
                for hit in &hits[1..] {
                    let _ = write!(extra_locations, ", {}", locations[hit]);
                }
                extra_locations.push_str(".\n");
            }
        }
        summary.push('\n');
    }
    if failures
        .iter()
        .flatten()
        .any(|f| matches!(f, Failure::Overlap(..)))
    {
        summary.push_str("Combine overlapping edits into one replacement.\n");
    }
    if !extra_locations.is_empty() {
        summary.push_str("Extend ambiguous old text with surrounding lines.\n");
    }
    // Every failing index and the common retry advice fit before optional
    // evidence is added. Give the first miss most of the evidence budget.
    let remaining = LIMIT - summary.len();
    let locations_budget = if miss.is_some() {
        remaining / 4
    } else {
        remaining
    };
    if extra_locations.len() <= locations_budget {
        summary.push_str(&extra_locations);
    } else {
        const OMITTED: &str = "Additional match locations omitted from the result.\n";
        if locations_budget >= OMITTED.len() {
            let mut room = locations_budget - OMITTED.len();
            for line in extra_locations.split_inclusive('\n') {
                if line.len() > room {
                    break;
                }
                summary.push_str(line);
                room -= line.len();
            }
            summary.push_str(OMITTED);
        }
    }
    if let Some(index) = miss {
        if failures.iter().flatten().count() > 1 {
            let _ = writeln!(summary, "Closest-block details for Edit {}.", index + 1);
        }
        let detail = closest(file, &olds[index], LIMIT - summary.len());
        summary.push_str(&detail);
    }
    summary.truncate(summary.trim_end().len());
    summary
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Candidate {
    start: usize,
    line: usize,
    // A substring inside a single source line.
    end: Option<usize>,
}

struct Search<'a> {
    old: Vec<&'a str>,
    anchors: Vec<(usize, &'a str)>,
    old_ends_with_newline: bool,
    old_limited: bool,
    exhausted: bool,
    candidates: Vec<Candidate>,
}

impl<'a> Search<'a> {
    fn new(old: &'a str) -> Self {
        let mut lines = old.split_terminator('\n');
        let old_lines: Vec<_> = lines.by_ref().take(SCORE_LINES).collect();
        let exhausted = lines.next().is_some();
        let mut anchors: Vec<_> = old_lines
            .iter()
            .map(|line| line.trim())
            .enumerate()
            .filter(|(_, line)| !line.is_empty())
            .map(|(index, line)| {
                (
                    line.chars().filter(|c| !c.is_whitespace()).count(),
                    index,
                    line,
                )
            })
            .collect();
        anchors.sort_unstable_by_key(|&(size, index, _)| (std::cmp::Reverse(size), index));
        Self {
            old: old_lines,
            anchors: anchors
                .into_iter()
                .take(ANCHORS)
                .map(|(_, index, line)| (index, prefix(line, ANCHOR_BYTES)))
                .collect(),
            old_ends_with_newline: old.ends_with('\n'),
            old_limited: exhausted,
            exhausted,
            candidates: Vec::new(),
        }
    }

    fn discover(&mut self, file: &str, folded: bool) {
        let anchors = self.anchors.clone();
        let folded_anchors: Vec<_> = if folded {
            anchors
                .iter()
                .map(|(_, anchor)| fold(anchor, |_, _| {}))
                .collect()
        } else {
            Vec::new()
        };
        let mut history = VecDeque::with_capacity(SCORE_LINES + 1);
        let mut offset = 0;
        for (row, line) in file.split_inclusive('\n').enumerate() {
            let line_number = row + 1;
            history.push_front(offset);
            history.truncate(SCORE_LINES + 1);
            let next = offset + line.len();
            let content = line.strip_suffix('\n').unwrap_or(line);
            let mut mapping = Vec::new();
            let searchable = if folded {
                if content.len() > FOLD_LINE_BYTES {
                    self.exhausted = true;
                    offset = next;
                    continue;
                }
                Cow::Owned(fold(content, |start, ch| {
                    mapping.extend(std::iter::repeat_n(
                        start..start + content[start..].chars().next().unwrap().len_utf8(),
                        ch.len_utf8(),
                    ));
                }))
            } else {
                Cow::Borrowed(content)
            };
            for (anchor_index, &(old_row, anchor)) in anchors.iter().enumerate() {
                let needle = if folded {
                    &folded_anchors[anchor_index]
                } else {
                    anchor
                };
                let mut hits = searchable.match_indices(needle).peekable();
                if hits.peek().is_none() {
                    continue;
                }
                // The anchor may be one row early or late when a line was added
                // or removed. History contains only the bounded scoring window.
                for back in old_row.saturating_sub(1)..=old_row + 1 {
                    if let Some(&start) = history.get(back) {
                        if !self.push(Candidate {
                            start,
                            line: line_number - back,
                            end: None,
                        }) {
                            return;
                        }
                    }
                }
                if old_row == 0
                    && next < file.len()
                    && !self.push(Candidate {
                        start: next,
                        line: line_number + 1,
                        end: None,
                    })
                {
                    return;
                }
                if self.old.len() == 1 && !self.old_ends_with_newline {
                    for (ordinal, (start, hit)) in hits.take(MATCH_LIMIT + 1).enumerate() {
                        if ordinal == MATCH_LIMIT {
                            self.exhausted = true;
                            break;
                        }
                        // A capped needle cannot supply the end of a partial-line span.
                        if self.old[0].trim().len() > ANCHOR_BYTES {
                            break;
                        }
                        let end = start + hit.len();
                        let (start, end) = if folded {
                            (mapping[start].start, mapping[end - 1].end)
                        } else {
                            (start, end)
                        };
                        if let Some(span) = partial(content, &self.old[0], start..end) {
                            if !self.push(Candidate {
                                start: offset + span.start,
                                line: line_number,
                                end: Some(offset + span.end),
                            }) {
                                return;
                            }
                        }
                    }
                }
            }
            offset = next;
        }
    }

    fn push(&mut self, candidate: Candidate) -> bool {
        if self.candidates.contains(&candidate) {
            return true;
        }
        if self.candidates.len() == CANDIDATES {
            self.exhausted = true;
            return false;
        }
        self.candidates.push(candidate);
        true
    }

    fn best<'b>(&'b self, file: &'b str) -> Option<Evidence<'b>> {
        self.candidates
            .iter()
            .filter_map(|&candidate| self.evaluate(file, candidate))
            .max_by_key(|e| (e.score, !e.limited, std::cmp::Reverse(e.block.start)))
    }

    fn evaluate<'b>(&'b self, file: &'b str, candidate: Candidate) -> Option<Evidence<'b>> {
        let end = candidate.end.unwrap_or(file.len());
        let window = prefix(&file[candidate.start..end], SCORE_BYTES);
        let window_cut = candidate.start + window.len() < end;
        let count = self.old.len();
        let mut rows: Vec<_> = window.split_inclusive('\n').take(count + 1).collect();
        let mut block_start = candidate.start;
        let mut block_end_adjustment = 0;
        // A multilined old can begin or end in the middle of a source row.
        if count > 1 && !rows.is_empty() {
            let first = rows[0].strip_suffix('\n').unwrap_or(rows[0]);
            if let Some(before) = first.strip_suffix(self.old[0]) {
                if !self.old[0].is_empty() && !before.trim().is_empty() {
                    rows[0] = &rows[0][before.len()..];
                    block_start += before.len();
                }
            }
            if rows.len() >= count && !self.old_ends_with_newline {
                let last = rows[count - 1];
                if let Some(after) = last.strip_prefix(self.old[count - 1]) {
                    if !self.old[count - 1].is_empty() && !after.trim().is_empty() {
                        rows[count - 1] = &last[..last.len() - after.len()];
                        block_end_adjustment = after.len();
                    }
                }
            }
        }

        let mismatch = self
            .old
            .iter()
            .zip(&rows)
            .position(|(&expected, &actual)| line_score(expected, content(actual)) == 0);
        let mut best = self.align(&rows, None, window_cut);
        if block_end_adjustment == 0 {
            if let Some(index) = mismatch {
                for shift in [Shift::Extra(index), Shift::Missing(index)] {
                    let alternative = self.align(&rows, Some(shift), window_cut);
                    // A recovered trimmed or folded row can exactly offset
                    // the shift penalty and still establish a better span.
                    if (alternative.score, alternative.matched) > (best.score, best.matched) {
                        best = alternative;
                    }
                }
            }
        }
        if best.matched * 2 < count && !best.distinctive {
            return None;
        }
        let block_rows = best.rows;
        let mut block_end = block_start
            + rows[..block_rows]
                .iter()
                .map(|row| row.len())
                .sum::<usize>();
        if !self.old_ends_with_newline && file.as_bytes()[block_start..block_end].ends_with(b"\n") {
            block_end -= 1;
        }
        let limited = block_rows == rows.len() && window_cut || self.old_limited;
        Some(Evidence {
            score: best.score,
            line: candidate.line,
            block: block_start..block_end,
            rows: block_rows,
            difference: best.difference,
            limited,
            anchored: best.first_match == Some(0) && best.last_match == block_rows.checked_sub(1),
        })
    }

    fn align<'b>(
        &'b self,
        rows: &[&'b str],
        shift: Option<Shift>,
        window_cut: bool,
    ) -> Alignment<'b> {
        let mut result = Alignment::default();
        let mut actual_row = 0;
        for (index, expected) in self.old.iter().copied().enumerate() {
            if shift == Some(Shift::Missing(index)) {
                result
                    .difference
                    .get_or_insert(Difference::Missing(index, expected));
                continue;
            }
            if shift == Some(Shift::Extra(index)) && actual_row < rows.len() {
                result
                    .difference
                    .get_or_insert(Difference::Extra(actual_row, content(rows[actual_row])));
                actual_row += 1;
            }
            let Some(&row) = rows.get(actual_row) else {
                result.difference.get_or_insert(if window_cut {
                    Difference::Unscored(actual_row)
                } else {
                    Difference::Missing(actual_row, expected)
                });
                continue;
            };
            let actual = content(row);
            let score = line_score(expected, actual);
            result.score += score;
            if score > 0 {
                result.matched += 1;
                result.first_match.get_or_insert(actual_row);
                result.last_match = Some(actual_row);
                result.distinctive |= expected
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .take(20)
                    .count()
                    == 20;
            }
            if expected != actual {
                result
                    .difference
                    .get_or_insert(Difference::Line(actual_row, expected, actual));
            }
            actual_row += 1;
        }
        result.rows = actual_row;
        if shift.is_some() {
            result.score = result.score.saturating_sub(1);
        }
        result
    }
}

fn content(row: &str) -> &str {
    row.strip_suffix('\n').unwrap_or(row)
}

fn partial(line: &str, old: &str, span: Range<usize>) -> Option<Range<usize>> {
    let leading = old.len() - old.trim_start().len();
    let trailing = old.len() - old.trim_end().len();
    let before = &line[..span.start];
    let after = &line[span.end..];
    // Prefer the whole line when the only surroundings are indentation
    // and trailing whitespace. Those differences are useful evidence.
    if before.trim().is_empty() && after.trim().is_empty() {
        return None;
    }
    let start = if before.ends_with(&old[..leading]) {
        span.start - leading
    } else {
        span.start
    };
    let end = if after.starts_with(&old[old.len() - trailing..]) {
        span.end + trailing
    } else {
        span.end
    };
    Some(start..end)
}

fn line_score(expected: &str, actual: &str) -> usize {
    if expected == actual {
        return 2;
    }
    if expected.len() > FOLD_LINE_BYTES || actual.len() > FOLD_LINE_BYTES {
        // Long common prefixes establish a useful location. They do not
        // establish equality or make a truncated block copyable.
        let head = prefix(expected, ANCHOR_BYTES);
        return usize::from(
            actual.starts_with(head)
                && head
                    .chars()
                    .filter(|ch| !ch.is_whitespace())
                    .take(20)
                    .count()
                    == 20,
        );
    }
    if expected.trim() == actual.trim() {
        return 1;
    }
    let folded = fold(expected, |_, _| {});
    usize::from(!folded.is_empty() && folded == fold(actual, |_, _| {}))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shift {
    Extra(usize),
    Missing(usize),
}

#[derive(Default)]
struct Alignment<'a> {
    score: usize,
    matched: usize,
    distinctive: bool,
    rows: usize,
    first_match: Option<usize>,
    last_match: Option<usize>,
    difference: Option<Difference<'a>>,
}

enum Difference<'a> {
    Line(usize, &'a str, &'a str),
    Missing(usize, &'a str),
    Extra(usize, &'a str),
    Unscored(usize),
}

struct Evidence<'a> {
    score: usize,
    line: usize,
    block: Range<usize>,
    rows: usize,
    difference: Option<Difference<'a>>,
    limited: bool,
    anchored: bool,
}

fn closest(file: &str, old: &str, budget: usize) -> String {
    let mut search = Search::new(old);
    search.discover(file, false);
    let best = if let Some(best) = search.best(file) {
        return best.render(file, budget, search.exhausted);
    } else if search.candidates.len() < CANDIDATES {
        search.discover(file, true);
        search.best(file)
    } else {
        search.exhausted = true;
        None
    };
    let Some(best) = best else {
        let message = if search.exhausted {
            format!("Closest-block search budget exhausted without enough similar text. {REREAD}")
        } else {
            format!("No similar block found in the searched file text. {REREAD}")
        };
        return prefix(&message, budget).to_owned();
    };
    best.render(file, budget, search.exhausted)
}

impl Evidence<'_> {
    fn render(&self, file: &str, budget: usize, exhausted: bool) -> String {
        let last = self.line + self.rows.saturating_sub(1);
        let mut message = String::new();
        if exhausted || self.limited {
            message.push_str("Closest-block search reached a candidate or comparison limit.\n");
        }
        let block = &file[self.block.clone()];
        let mut excerpt = String::new();
        match self.difference {
            Some(Difference::Line(row, old, actual)) => {
                let reason = difference(old, actual);
                let _ = writeln!(message, "Line {} {}.", self.line + row, reason);
                let _ = writeln!(
                    excerpt,
                    "File line: {}\nRequested line: {}",
                    escaped(actual, EXCERPT_BYTES),
                    escaped(old, EXCERPT_BYTES)
                );
                if self.rows > 1 {
                    let nearby = if row > 0 { row - 1 } else { 1 };
                    if let Some(text) = block.split('\n').nth(nearby) {
                        let line = self.line + nearby;
                        let _ =
                            writeln!(excerpt, "Nearby file line {line}: {}", escaped(text, 120));
                    }
                }
            }
            Some(Difference::Missing(row, expected)) => {
                let _ = writeln!(
                    message,
                    "Expected line missing near line {}.",
                    self.line + row
                );
                let _ = writeln!(
                    excerpt,
                    "Expected line: {}",
                    escaped(expected, EXCERPT_BYTES)
                );
            }
            Some(Difference::Extra(row, actual)) => {
                let _ = writeln!(message, "Extra file line at line {}.", self.line + row);
                let _ = writeln!(excerpt, "Extra line: {}", escaped(actual, EXCERPT_BYTES));
            }
            Some(Difference::Unscored(row)) => {
                let _ = writeln!(
                    message,
                    "Comparison stopped before line {}.",
                    self.line + row
                );
            }
            None => message.push_str("The line span or its final newline differs.\n"),
        }
        let location = if self.line == last {
            format!("line {}", self.line)
        } else {
            format!("lines {}–{last}", self.line)
        };
        let block_header = format!("Closest block, {location} (may not be your target):\n");
        let block_footer =
            "If this is the code you meant, copy old from it. Otherwise reread the file.";
        if !block.ends_with('\n') {
            message.push_str("The closest block does not include its separator newline.\n");
        }
        let separator = if block.ends_with('\n') { "" } else { "\n" };
        if self.anchored
            && !self.limited
            && self.rows <= BLOCK_LINES
            && message.len()
                + block_header.len()
                + block.len()
                + separator.len()
                + block_footer.len()
                <= budget
            && !block
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
        {
            let mut suggested = block_header;
            suggested.push_str(block);
            suggested.push_str(separator);
            suggested.push_str(block_footer);
            suggested.push('\n');
            suggested.push_str(&message);
            return suggested;
        } else {
            let _ = writeln!(message, "Closest candidate near {location}.");
            let label = "Escaped excerpt (… marks truncation):\n";
            if excerpt.is_empty() {
                let _ = writeln!(
                    excerpt,
                    "File block start: {}",
                    escaped(block, EXCERPT_BYTES)
                );
            }
            if message.len() + label.len() + excerpt.len() + REREAD.len() <= budget {
                message.push_str(label);
                message.push_str(&excerpt);
            }
            message.push_str(REREAD);
        }
        if message.len() > budget {
            return prefix(REREAD, budget).to_owned();
        }
        message
    }
}

fn difference(old: &str, actual: &str) -> String {
    if old.len() > FOLD_LINE_BYTES || actual.len() > FOLD_LINE_BYTES {
        return "differs (long line, comparison limited)".into();
    }
    if old.trim_start() == actual.trim_start() {
        return format!(
            "differs in indentation (file {}, requested {})",
            indentation(actual),
            indentation(old)
        );
    }
    if old.trim_end() == actual.trim_end() {
        return "differs in trailing whitespace".into();
    }
    if (old.contains('\t') || actual.contains('\t'))
        && old.split_whitespace().eq(actual.split_whitespace())
    {
        return "differs in tabs versus spaces".into();
    }
    if old.to_lowercase() == actual.to_lowercase() {
        return "differs in letter case".into();
    }
    if old
        .chars()
        .map(punctuation)
        .eq(actual.chars().map(punctuation))
    {
        let points = actual
            .chars()
            .chain(old.chars())
            .filter(|&ch| punctuation(ch) != ch)
            .take(4)
            .map(|ch| format!("U+{:04X}", u32::from(ch)))
            .collect::<Vec<_>>();
        return format!("differs in Unicode punctuation ({})", points.join(", "));
    }
    if old
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .eq(actual.chars().filter(|ch| !ch.is_whitespace()))
    {
        return "differs in internal whitespace".into();
    }
    "differs in content".into()
}

fn indentation(line: &str) -> String {
    let whitespace = &line[..line.len() - line.trim_start().len()];
    let spaces = whitespace.bytes().filter(|&byte| byte == b' ').count();
    let tabs = whitespace.bytes().filter(|&byte| byte == b'\t').count();
    if spaces + tabs != whitespace.len() {
        return format!("{} (escaped)", escaped(whitespace, 64));
    }
    format!(
        "{spaces} {}, {tabs} {}",
        if spaces == 1 { "space" } else { "spaces" },
        if tabs == 1 { "tab" } else { "tabs" }
    )
}

fn punctuation(ch: char) -> char {
    match ch {
        '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' => '\'',
        '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{201f}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{00a0}' | '\u{202f}' => ' ',
        _ => ch,
    }
}

fn fold(text: &str, mut map: impl FnMut(usize, char)) -> String {
    let mut folded = String::with_capacity(text.len());
    for (start, ch) in text.char_indices().filter(|(_, ch)| !ch.is_whitespace()) {
        for lower in punctuation(ch).to_lowercase() {
            map(start, lower);
            folded.push(lower);
        }
    }
    folded
}

fn prefix(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max)]
}

pub(super) fn escaped(text: &str, limit: usize) -> String {
    let mut output = String::from("\"");
    for ch in text.chars() {
        let escaped = ch.escape_debug();
        if output.len() + escaped.clone().map(char::len_utf8).sum::<usize>() + "…\"".len() > limit
        {
            output.push('…');
            break;
        }
        output.extend(escaped);
    }
    output.push('"');
    output
}

pub(super) fn display_path(path: &Path) -> String {
    escaped(&path.to_string_lossy(), 320)
}

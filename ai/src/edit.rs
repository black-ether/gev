//! Native exact replacement, guarded range edits and file creation.

mod batch;
pub(crate) use batch::{apply as apply_batch, BatchReport};

mod diagnostic;
mod evidence;
pub(crate) use evidence::{count_lines, DIFF_LIMIT};
mod range;
pub(crate) use range::{RangeDetails, RangeOutcome};
mod target;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::client::{CreateEdit, ExactEdit};
#[cfg(test)]
use crate::client::Replacement;

pub(crate) use diagnostic::refusal as bounded_refusal;
pub(crate) fn summary_path(path: &str) -> String {
    if path.chars().any(char::is_control) {
        diagnostic::display_path(Path::new(path))
    } else {
        path.to_owned()
    }
}

const BUDGET_MESSAGE: &str =
    "This list exceeds the 64 MiB combined input and output limit. Split it into smaller edit calls.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Validate,
    Stage,
    Recheck,
    Publish,
}

#[derive(Debug)]
struct WriteFailure {
    phase: Phase,
    reason: &'static str,
    message: String,
    cleanup_failed: bool,
}

impl WriteFailure {
    fn new(phase: Phase, reason: &'static str, message: String) -> Self {
        Self {
            phase,
            reason,
            message,
            cleanup_failed: false,
        }
    }

    fn exact(message: String) -> Self {
        Self::new(Phase::Validate, "exact_match_failed", message)
    }

    fn target(phase: Phase, error: target::CommitError) -> Self {
        let reason = match error {
            target::CommitError::Changed(_) => "snapshot_changed",
            target::CommitError::Permission(_) => "permission_denied",
            target::CommitError::Budget(_) => "batch_size_limit",
            target::CommitError::Io(_) => "io",
        };
        Self::new(phase, reason, error.into())
    }
}

const MATCH_LIMIT: usize = 5;

/// The exact bytes validated and committed, available to a subsequent recorder.
#[derive(Debug)]
pub(crate) struct AppliedEdit {
    pub(crate) path: PathBuf,
    pub(crate) before: Vec<u8>,
    pub(crate) after: Vec<u8>,
    spans: Vec<(Range<usize>, Range<usize>)>,
}

const MAX_COORDINATES: usize = 8;

fn line_at(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset.min(text.len())]
        .iter()
        .filter(|&&byte| byte == b'\n')
        .count()
        + 1
}

fn resulting_line_range(text: &str, span: &Range<usize>) -> (usize, usize) {
    if span.is_empty() {
        let lines = text.bytes().filter(|&byte| byte == b'\n').count()
            + usize::from(!text.is_empty() && !text.ends_with('\n'));
        let line = line_at(text, span.start).min(lines.max(1));
        return (line, line);
    }
    (
        line_at(text, span.start),
        line_at(text, span.end - 1),
    )
}

impl AppliedEdit {
    pub(crate) fn message(&self, supplied_path: &str, pairs: usize) -> String {
        let after = std::str::from_utf8(&self.after).expect("edit produces UTF-8");
        let mut single_line = self.spans.len() == 1;
        let mut coordinates = Vec::new();
        for (index, (_, new)) in self.spans.iter().enumerate() {
            if index == MAX_COORDINATES {
                coordinates.push("…".to_owned());
                break;
            }
            let (start, end) = resulting_line_range(after, new);
            if single_line && start != end {
                single_line = false;
            }
            coordinates.push(if start == end {
                start.to_string()
            } else {
                format!("{start}–{end}")
            });
        }
        let word = if single_line { "line" } else { "lines" };
        let noun = if pairs == 1 { "replacement" } else { "replacements" };
        format!(
            "Edited {}: {pairs} {noun} ({word} {}).",
            summary_path(supplied_path),
            coordinates.join(", ")
        )
    }
}

impl CreateEdit {
    pub(crate) fn apply(&self, base: Option<&Path>) -> (BatchReport, Option<AppliedEdit>) {
        let result = target::CreateTarget::open(&self.path, base)
            .and_then(|target| target.commit(self.content.as_bytes()));
        match result {
            Ok(path) => {
                let after = self.content.as_bytes().to_vec();
                let report = BatchReport::created(&self.path, after.len());
                (
                    report,
                    Some(AppliedEdit {
                        path,
                        before: Vec::new(),
                        after,
                        spans: Vec::new(),
                    }),
                )
            }
            Err(error) => (BatchReport::create_failure(&self.path, error), None),
        }
    }
}

impl ExactEdit {
    pub(crate) fn apply(&self, base: Option<&Path>) -> Result<AppliedEdit, String> {
        self.apply_with(
            base,
            |file, bytes| std::io::Write::write_all(file, bytes),
            || {},
        )
    }

    fn apply_with(
        &self,
        base: Option<&Path>,
        write: impl FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
        before_recheck: impl FnOnce(),
    ) -> Result<AppliedEdit, String> {
        self.apply_detailed(base, write, before_recheck)
            .map_err(|error| error.message)
    }

    fn apply_detailed(
        &self,
        base: Option<&Path>,
        write: impl FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
        before_recheck: impl FnOnce(),
    ) -> Result<AppliedEdit, WriteFailure> {
        self.validate_pair_count().map_err(WriteFailure::exact)?;
        let target = target::Snapshot::read_checked(&self.path, base)
            .map_err(|error| WriteFailure::target(Phase::Validate, error))?;
        let (after, spans) = self.bounded_replacement_bytes(&target.path, &target.bytes, None)?;
        let (path, before) = target
            .commit_phased(&after, None, write, before_recheck)
            .map_err(|failure| WriteFailure {
                cleanup_failed: failure.cleanup_failed,
                ..WriteFailure::target(failure.phase, failure.error)
            })?;
        Ok(AppliedEdit {
            path,
            before,
            after,
            spans,
        })
    }

    #[cfg(test)]
    fn replacement_bytes(&self, path: &Path, bytes: &[u8]) -> Result<Splice, String> {
        self.bounded_replacement_bytes(path, bytes, None)
            .map_err(|error| error.message)
    }

    fn bounded_replacement_bytes(
        &self,
        path: &Path,
        bytes: &[u8],
        limit: Option<usize>,
    ) -> Result<Splice, WriteFailure> {
        let text = utf8(path, bytes).map_err(WriteFailure::exact)?;
        let raw = text.strip_prefix('\u{feff}').unwrap_or(text);
        let normalized = normalize(raw);
        let olds: Vec<_> = self.edits.iter().map(|edit| normalize(&edit.old)).collect();
        let news: Vec<_> = self.edits.iter().map(|edit| normalize(&edit.new)).collect();

        let mut spans = Vec::with_capacity(self.edits.len());
        let mut failures = vec![None; self.edits.len()];
        for (index, (old, new)) in olds.iter().zip(&news).enumerate() {
            failures[index] = if old.is_empty() {
                Some(Failure::Empty)
            } else if old.starts_with('\u{feff}') {
                Some(Failure::Bom)
            } else if old == new {
                Some(Failure::NoOp)
            } else {
                let hits = occurrences(&normalized, old);
                match hits.as_slice() {
                    [] => Some(Failure::Missing),
                    [start] => {
                        spans.push((*start..*start + old.len(), index));
                        None
                    }
                    _ => Some(Failure::Ambiguous(hits)),
                }
            };
        }

        spans.sort_unstable_by_key(|(span, index)| (span.start, *index));
        for (i, (left, left_index)) in spans.iter().enumerate() {
            for (right, right_index) in &spans[i + 1..] {
                if right.start >= left.end {
                    break;
                }
                let shared = right.start..left.end.min(right.end);
                failures[*left_index]
                    .get_or_insert_with(|| Failure::Overlap(*right_index, shared.clone()));
                failures[*right_index].get_or_insert(Failure::Overlap(*left_index, shared));
            }
        }
        if failures.iter().any(Option::is_some) {
            return Err(WriteFailure::exact(diagnostic::validation(
                path,
                &normalized,
                &olds,
                &failures,
            )));
        }
        splice(text, raw, &spans, &news, limit)
    }
}

fn utf8<'a>(path: &Path, bytes: &'a [u8]) -> Result<&'a str, String> {
    std::str::from_utf8(bytes).map_err(|error| {
        diagnostic::file_refusal(
            path,
            &format!(
                "Invalid UTF-8 at byte offset {}. Use shell or an encoding-aware editor.",
                error.valid_up_to()
            ),
        )
    })
}

#[derive(Clone)]
enum Failure {
    Empty,
    Bom,
    NoOp,
    Missing,
    Ambiguous(Vec<usize>),
    Overlap(usize, Range<usize>),
}

fn normalize(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

fn occurrences(text: &str, needle: &str) -> Vec<usize> {
    let mut hits = Vec::new();
    let mut start = 0;
    while let Some(offset) = text[start..].find(needle) {
        let hit = start + offset;
        hits.push(hit);
        if hits.len() == MATCH_LIMIT {
            break;
        }
        // Resume after one character so overlapping occurrences still count.
        start = hit + text[hit..].chars().next().unwrap().len_utf8();
    }
    hits
}

type Splice = (Vec<u8>, Vec<(Range<usize>, Range<usize>)>);

struct Splicer<'a> {
    original: &'a [u8],
    out: Vec<u8>,
    spans: Vec<(Range<usize>, Range<usize>)>,
    last: usize,
}

impl<'a> Splicer<'a> {
    fn new(original: &'a str, changes: usize) -> Self {
        Self::with_capacity(original, changes, original.len())
    }

    fn with_capacity(original: &'a str, changes: usize, size: usize) -> Self {
        Self {
            original: original.as_bytes(),
            out: Vec::with_capacity(size),
            spans: Vec::with_capacity(changes),
            last: 0,
        }
    }

    /// Changes are supplied in original byte order, with no overlaps.
    fn push(&mut self, old: Range<usize>, write_new: impl FnOnce(&mut Vec<u8>)) -> Range<usize> {
        self.out.extend_from_slice(&self.original[self.last..old.start]);
        let start = self.out.len();
        write_new(&mut self.out);
        let new = start..self.out.len();
        self.last = old.end;
        self.spans.push((old, new.clone()));
        new
    }

    fn finish(mut self) -> Splice {
        self.out.extend_from_slice(&self.original[self.last..]);
        (self.out, self.spans)
    }
}

/// Map sorted normalized boundaries back to raw byte boundaries with one
/// forward pass. A CRLF maps to one byte and can never be split by a span.
fn splice(
    text: &str,
    raw: &str,
    spans: &[(Range<usize>, usize)],
    news: &[Cow<'_, str>],
    limit: Option<usize>,
) -> Result<Splice, WriteFailure> {
    let bom = text.len() - raw.len();
    let mut crlf = raw
        .match_indices("\r\n")
        .map(|(offset, _)| offset)
        .peekable();
    let mut removed = 0;
    let mut raw_offset = |offset| {
        while crlf.next_if(|at| *at < offset + removed).is_some() {
            removed += 1;
        }
        offset + removed
    };
    let dominant = dominant_ending(raw);
    let raw_spans: Vec<_> = spans
        .iter()
        .map(|(span, index)| {
            let start = raw_offset(span.start) + bom;
            let end = raw_offset(span.end) + bom;
            (start..end, *index)
        })
        .collect();
    let size = if let Some(limit) = limit {
        let mut size = text.len();
        for (span, index) in &raw_spans {
            size -= span.len();
            replacement_chunks(&news[*index], &text[span.clone()], dominant, |chunk| {
                size += chunk.len();
            });
        }
        if size > limit {
            return Err(WriteFailure::new(
                Phase::Validate,
                "batch_size_limit",
                BUDGET_MESSAGE.into(),
            ));
        }
        size
    } else {
        text.len()
    };
    let mut splicer = Splicer::with_capacity(text, spans.len(), size);
    for (span, index) in raw_spans {
        splicer.push(span.clone(), |out| {
            write_replacement(out, &news[index], &text[span], dominant);
        });
    }
    Ok(splicer.finish())
}

fn write_replacement(out: &mut Vec<u8>, new: &str, matched: &str, dominant: &[u8]) {
    replacement_chunks(new, matched, dominant, |chunk| out.extend_from_slice(chunk));
}

fn replacement_chunks(new: &str, matched: &str, dominant: &[u8], mut visit: impl FnMut(&[u8])) {
    let mut endings = matched
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|line| {
            if line.ends_with("\r\n") {
                b"\r\n".as_slice()
            } else {
                b"\n".as_slice()
            }
        });
    let mut ending = dominant;
    for line in new.split_inclusive('\n') {
        if let Some(content) = line.strip_suffix('\n') {
            ending = endings.next().unwrap_or(ending);
            visit(content.as_bytes());
            visit(ending);
        } else {
            visit(line.as_bytes());
        }
    }
}

fn dominant_ending(raw: &str) -> &'static [u8] {
    let mut crlf = 0;
    let mut lf = 0;
    for line in raw.split_inclusive('\n') {
        if line.ends_with("\r\n") {
            crlf += 1;
        } else if line.ends_with('\n') {
            lf += 1;
        }
    }
    if crlf > lf {
        b"\r\n"
    } else {
        b"\n"
    }
}

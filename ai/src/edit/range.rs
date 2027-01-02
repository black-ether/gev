//! Snapshot-based whole-line operations and their range proof.

mod recovery;
#[cfg(test)]
mod tests;

use std::fmt::Write as _;
use std::ops::Range;
use std::path::Path;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserializer as _, Serialize};

use super::diagnostic::{escaped, refusal};
use super::evidence::normalized;
use super::target::{CommitGuard, DestinationTarget, Snapshot};
use super::{dominant_ending, normalize, utf8, write_replacement, AppliedEdit, Splicer};
use crate::ailog::sha256_digest;
use crate::client::{
    EditArguments, NativeArguments, NativeCall, RangeEdit, RangeOperation, RELOCATION_GUIDANCE,
};
use recovery::{destination_slot, verify_source, RangeRefusal};

const EXCERPT_BYTES: usize = 240;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
struct Coordinates {
    start: usize,
    end: usize,
}

impl Coordinates {
    fn len(self) -> usize {
        self.end - self.start + 1
    }
}

#[derive(Debug, Serialize)]
struct RangeProof {
    #[serde(flatten)]
    coordinates: Coordinates,
    line_count: usize,
    byte_count: usize,
    fingerprint: String,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct RangeDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    op: Option<&'static str>,
    #[serde(flatten)]
    source: Option<RecordedSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    destination_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    destination_before: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<RangeProof>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_search: Option<&'static str>,
    correction_offered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<&'static str>,
}

#[derive(Debug, Serialize)]
struct RecordedSource {
    source_path: String,
    source_start: usize,
    source_end: usize,
}

impl RangeDetails {
    pub(crate) fn refused_call(call: &NativeCall, failure: &'static str) -> Option<Self> {
        let mut details = match &call.decoded_arguments {
            Ok(NativeArguments::Edit(EditArguments::Range(edit))) => edit.details(),
            Err(_) => {
                let mut hint = RangeHint::default();
                // Keep top-level fields seen before a syntax error. These hints
                // are only used for recording, after strict decoding refused.
                let _ = serde_json::Deserializer::from_str(&call.arguments_json)
                    .deserialize_map(&mut hint);
                if !hint.is_range {
                    return None;
                }
                Self {
                    op: hint.op,
                    ..Self::default()
                }
            }
            _ => return None,
        };
        details.failure = Some(failure);
        Some(details)
    }
}

#[derive(Default)]
struct RangeHint {
    is_range: bool,
    op: Option<&'static str>,
}

impl<'de> Visitor<'de> for &mut RangeHint {
    type Value = ();

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an edit arguments object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<(), A::Error> {
        while let Some(key) = fields.next_key::<String>()? {
            if key == "op" {
                let op = fields.next_value::<serde_json::Value>()?;
                if op.as_str() != Some("replace") {
                    self.is_range = true;
                    self.op = match op.as_str() {
                        Some("inspect") => Some("inspect"),
                        Some("move") => Some("move"),
                        Some("copy") => Some("copy"),
                        Some("delete") => Some("delete"),
                        Some("replace_range") => Some("replace_range"),
                        _ => None,
                    };
                }
            } else {
                self.is_range |= matches!(key.as_str(), "source" | "destination");
                fields.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct RangeOutcome {
    pub(crate) result: Result<RangeSuccess, String>,
    pub(crate) details: RangeDetails,
}

#[derive(Debug)]
pub(crate) struct RangeSuccess {
    pub(crate) message: String,
    pub(crate) applied: Option<AppliedEdit>,
}

/// Original byte starts followed by an EOF sentinel. The first offset skips
/// a leading BOM, and the sentinel never represents a line of its own.
struct LineMap<'a> {
    text: &'a str,
    starts: Vec<usize>,
}

impl<'a> LineMap<'a> {
    fn new(text: &'a str) -> Self {
        let raw = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut offset = text.len() - raw.len();
        let mut starts = vec![offset];
        for line in raw.split_inclusive('\n') {
            offset += line.len();
            starts.push(offset);
        }
        Self { text, starts }
    }

    fn len(&self) -> usize {
        self.starts.len() - 1
    }

    fn raw(&self) -> &'a str {
        &self.text[self.starts[0]..]
    }

    fn span(&self, range: Coordinates) -> Range<usize> {
        self.starts[range.start - 1]..self.starts[range.end]
    }

    fn line(&self, number: usize) -> &'a str {
        let span = self.span(Coordinates {
            start: number,
            end: number,
        });
        normalized(&self.text[span]).0
    }

    fn proof(&self, coordinates: Coordinates) -> RangeProof {
        let bytes = &self.text.as_bytes()[self.span(coordinates)];
        let line_count = coordinates.len();
        let digest = range_digest(bytes);
        let fingerprint = format!("rf1.{line_count}.{:032x}", u128::from_be_bytes(digest));
        RangeProof {
            coordinates,
            line_count,
            byte_count: bytes.len(),
            fingerprint,
        }
    }

    fn proof_for_bytes(&self, span: Range<usize>) -> Option<RangeProof> {
        let start = span.start.max(self.starts[0]);
        if start >= span.end {
            return None;
        }
        // If a replacement joins its successor, include that full line.
        let coordinates = Coordinates {
            start: self.starts.partition_point(|offset| *offset <= start),
            end: self.starts.partition_point(|offset| *offset < span.end),
        };
        Some(self.proof(coordinates))
    }

    fn excerpt(&self, number: usize) -> String {
        escaped(self.line(number), EXCERPT_BYTES)
    }
}

fn range_digest(bytes: &[u8]) -> [u8; 16] {
    sha256_digest(bytes)[..16]
        .try_into()
        .expect("SHA-256 supplies 32 bytes")
}

impl RangeEdit {
    fn details(&self) -> RangeDetails {
        let destination = match &self.operation {
            RangeOperation::Move { destination, .. } | RangeOperation::Copy { destination, .. } => {
                Some(destination)
            }
            _ => None,
        };
        RangeDetails {
            op: Some(self.operation.name()),
            source: Some(RecordedSource {
                source_path: self.source.path.clone(),
                source_start: self.source.start,
                source_end: self.source.end,
            }),
            destination_path: destination.map(|slot| slot.path.clone()),
            destination_before: destination.map(|slot| slot.before),
            ..RangeDetails::default()
        }
    }

    pub(crate) fn apply(&self, base: Option<&Path>) -> RangeOutcome {
        self.apply_with(base, || {})
    }

    fn apply_with(&self, base: Option<&Path>, before_recheck: impl FnOnce()) -> RangeOutcome {
        let mut details = self.details();
        let result = self
            .execute(base, &mut details, before_recheck)
            .map_err(|error| {
                details.failure = Some(error.kind);
                details.source_search = error.source_search;
                details.correction_offered = error.correction_offered;
                error.message
            });
        RangeOutcome { result, details }
    }

    fn execute(
        &self,
        base: Option<&Path>,
        details: &mut RangeDetails,
        before_recheck: impl FnOnce(),
    ) -> Result<RangeSuccess, RangeRefusal> {
        let path = &self.source.path;
        let requested = Coordinates {
            start: self.source.start,
            end: self.source.end,
        };
        if let RangeOperation::Inspect { first, last } = &self.operation {
            let target = Snapshot::read_only(path, base)?;
            let lines = read_lines(&target)?;
            let (message, proof) = inspect(&lines, requested, first, last, path)?;
            details.result = Some(proof);
            return Ok(RangeSuccess {
                message,
                applied: None,
            });
        }
        let source = if matches!(
            self.operation,
            RangeOperation::Move { .. } | RangeOperation::Copy { .. }
        ) {
            Snapshot::read_only(path, base)?
        } else {
            Snapshot::read(path, base)?
        };
        let lines = read_lines(&source)?;
        let text = lines.text;
        let shown_source = shown_path(path);
        let mut destination_snapshot = None;
        let mut alias = None;

        let (plan, mut message) = match &self.operation {
            RangeOperation::Inspect { .. } => unreachable!("inspect settled above"),
            RangeOperation::Delete { proof } | RangeOperation::Replace { proof, .. } => {
                let span = verify_source(&lines, requested, proof)?;
                let mut plan = Mutation::new(text, 1);
                let (verb, new) = match &self.operation {
                    RangeOperation::Replace { new, .. } => ("Replaced", new.as_str()),
                    _ => ("Deleted", ""),
                };
                let removes_unterminated_line = new.is_empty()
                    && span.end == text.len()
                    && !text.ends_with('\n')
                    && requested.start > 1;
                plan.surviving = plan.splicer.push(span.clone(), |out| {
                    write_replacement(
                        out,
                        &normalize(new),
                        &text[span],
                        dominant_ending(lines.raw()),
                    );
                });
                let Coordinates { start, end } = requested;
                let mut message = format!("{verb} {shown_source}:{start}–{end}.");
                if removes_unterminated_line {
                    message.push_str(" The preceding line's ending now terminates the file.");
                }
                (plan, message)
            }
            RangeOperation::Move { proof, destination }
            | RangeOperation::Copy { proof, destination } => {
                let span = verify_source(&lines, requested, proof)?;
                let moving = matches!(self.operation, RangeOperation::Move { .. });
                let other_lines;
                let placement = match source.destination(&destination.path, base)? {
                    DestinationTarget::Same(path) => {
                        alias = Some(path);
                        &lines
                    }
                    DestinationTarget::Hardlink => return Err(RangeRefusal::new(
                        "hardlink_alias",
                        "Source and destination are distinct hardlink entries for one file. Resolve the paths before retrying or using copy then delete.",
                    )),
                    DestinationTarget::Distinct(_) if moving => return Err(RangeRefusal::new(
                        "cross_file_move",
                        &format!("Move works only within one file. {RELOCATION_GUIDANCE}"),
                    )),
                    DestinationTarget::Distinct(other) => {
                        let snapshot = destination_snapshot.insert(other.snapshot()?);
                        other_lines = read_lines(snapshot)?;
                        &other_lines
                    }
                };
                let offset = destination_slot(placement, destination)?;
                if moving {
                    check_move_slot(requested, destination.before)?;
                }
                let mut plan = Mutation::new(placement.text, if moving { 2 } else { 1 });
                let copied = &text.as_bytes()[span.clone()];
                let separators = plan.insert(placement, copied, offset, moving.then_some(span));
                let verb = if moving { "Moved" } else { "Copied" };
                let Coordinates { start, end } = requested;
                let shown_destination = shown_path(&destination.path);
                let message = format!("{verb} {shown_source}:{start}–{end} to {shown_destination}");
                (plan, message + separators)
            }
        };

        let Mutation { splicer, surviving } = plan;
        let (after, spans) = splicer.finish();
        let cross_file = destination_snapshot.is_some();
        let proof = if surviving.is_empty() {
            None
        } else {
            let new_lines = LineMap::new(std::str::from_utf8(&after).expect("edit produces UTF-8"));
            new_lines.proof_for_bytes(surviving)
        };
        if let Some(proof) = &proof {
            let Coordinates { start, end } = proof.coordinates;
            if cross_file {
                let _ = write!(
                    message,
                    " Destination lines {start}–{end}. Destination fingerprint {}. To complete a relocation, delete using the original source coordinates and fingerprint. Verify the destination first if it may have changed.",
                    proof.fingerprint
                );
            } else {
                let _ = write!(
                    message,
                    " Result lines {start}–{end}. Fingerprint {}.",
                    proof.fingerprint
                );
            }
        }

        let (target, guard, role) = match destination_snapshot {
            Some(destination) => (
                destination,
                Some(CommitGuard::CopySource(&source)),
                "destination",
            ),
            None => (
                source,
                alias.as_deref().map(CommitGuard::Alias),
                "same_file",
            ),
        };
        let (path, before) =
            target.commit(&after, guard, std::io::Write::write_all, before_recheck)?;
        details.role = Some(role);
        details.result = proof;
        Ok(RangeSuccess {
            message,
            applied: Some(AppliedEdit {
                path,
                before,
                after,
                spans,
            }),
        })
    }
}

fn read_lines(target: &Snapshot) -> Result<LineMap<'_>, RangeRefusal> {
    let text = utf8(&target.path, &target.bytes)
        .map_err(|message| RangeRefusal::with_message("invalid_utf8", message))?;
    Ok(LineMap::new(text))
}

fn shown_path(path: &str) -> String {
    if path.len() > EXCERPT_BYTES || path.chars().any(char::is_control) {
        escaped(path, EXCERPT_BYTES)
    } else {
        path.to_owned()
    }
}

fn inspect(
    lines: &LineMap<'_>,
    requested: Coordinates,
    first: &str,
    last: &str,
    path: &str,
) -> Result<(String, RangeProof), RangeRefusal> {
    let Coordinates { start, end } = requested;
    if start == 0 || start > end || end > lines.len() {
        let kind = if start != 0 && start <= end {
            "range_out_of_bounds"
        } else {
            "invalid_range"
        };
        return Err(RangeRefusal::new(
            kind,
            &format!(
                "Inspect refused. Invalid source range {start}–{end}. The file has {} lines.",
                lines.len()
            ),
        ));
    }
    let mut mismatches = String::new();
    for (field, line, expected) in [("source.first", start, first), ("source.last", end, last)] {
        if expected != lines.line(line) {
            let _ = write!(
                mismatches,
                " `{field}` does not match line {line}. Current text: {}.",
                lines.excerpt(line)
            );
        }
    }
    if !mismatches.is_empty() {
        return Err(RangeRefusal::new("inspect_boundary_mismatch", &format!(
            "Inspect refused.{mismatches} No fingerprint issued. Confirm the intended range and retry inspect."
        )));
    }
    let proof = lines.proof(requested);
    let mut message = format!(
        "Inspected {}:{start}–{end} ({} lines, {} bytes). Fingerprint {}. Check the preview before mutating. Read more source context if needed.\nPreview:",
        shown_path(path), proof.line_count, proof.byte_count, proof.fingerprint,
    );
    let first_end = end.min(start + 2);
    let last_start = first_end.saturating_add(1).max(end.saturating_sub(2));
    for number in (start..=first_end).chain(last_start..=end) {
        if number == last_start && last_start > first_end + 1 {
            message.push_str("\n…");
        }
        let _ = write!(message, "\n{number}: {}", lines.excerpt(number));
    }
    Ok((message, proof))
}

fn check_move_slot(source: Coordinates, before: usize) -> Result<(), RangeRefusal> {
    if before == source.start || before == source.end + 1 {
        return Err(RangeRefusal::new(
            "move_no_op",
            "That destination is a no-op for move. Choose a different destination slot.",
        ));
    }
    if before > source.start && before <= source.end {
        return Err(RangeRefusal::new(
            "move_inside_source",
            "The destination is inside the moving source range. Choose a slot outside the range.",
        ));
    }
    Ok(())
}

struct Mutation<'a> {
    splicer: Splicer<'a>,
    surviving: Range<usize>,
}

impl<'a> Mutation<'a> {
    fn new(text: &'a str, changes: usize) -> Self {
        Self {
            splicer: Splicer::new(text, changes),
            surviving: 0..0,
        }
    }

    fn insert(
        &mut self,
        lines: &LineMap<'a>,
        bytes: &[u8],
        offset: usize,
        cut: Option<Range<usize>>,
    ) -> &'static str {
        let original = lines.text;
        let append = offset == original.len();
        let leading = append && !lines.raw().is_empty() && !original.ends_with('\n');
        let trailing = !append && !bytes.ends_with(b"\n");
        let ending = if leading || trailing {
            dominant_ending(lines.raw())
        } else {
            b"\n"
        };

        if let Some(source) = cut.as_ref().filter(|source| source.start < offset) {
            self.splicer.push(source.clone(), |_| {});
        }
        let inserted = self.splicer.push(offset..offset, |out| {
            if leading {
                out.extend_from_slice(ending);
            }
            out.extend_from_slice(bytes);
            if trailing {
                out.extend_from_slice(ending);
            }
        });
        self.surviving = inserted.start + if leading { ending.len() } else { 0 }..inserted.end;
        if let Some(source) = cut.filter(|source| source.start > offset) {
            self.splicer.push(source, |_| {});
        }

        match (leading, trailing, ending) {
            (true, _, b"\r\n") => ". Added a CRLF separator before the inserted range.",
            (true, _, _) => ". Added an LF separator before the inserted range.",
            (_, true, b"\r\n") => ". Added a CRLF separator after the inserted range.",
            (_, true, _) => ". Added an LF separator after the inserted range.",
            _ => ".",
        }
    }
}

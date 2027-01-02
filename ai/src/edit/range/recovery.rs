//! Proof verification and bounded diagnostics for stale coordinates.

use std::fmt::Write as _;
use std::ops::Range;

use super::{range_digest, refusal, Coordinates, LineMap};
use crate::client::{Destination, Fingerprint};
use crate::edit::target::CommitError;

const SEARCH_CANDIDATES: usize = 4096;
const SEARCH_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug)]
pub(super) struct RangeRefusal {
    pub(super) kind: &'static str,
    pub(super) message: String,
    pub(super) correction_offered: bool,
    pub(super) source_search: Option<&'static str>,
}

impl RangeRefusal {
    pub(super) fn new(kind: &'static str, reason: &str) -> Self {
        Self::with_message(kind, refusal(reason))
    }

    pub(super) fn with_message(kind: &'static str, message: String) -> Self {
        Self {
            kind,
            message,
            correction_offered: false,
            source_search: None,
        }
    }

    fn stale(kind: &'static str, reason: &str, offered: bool) -> Self {
        Self {
            correction_offered: offered,
            ..Self::new(kind, reason)
        }
    }
}

impl From<String> for RangeRefusal {
    fn from(message: String) -> Self {
        Self::with_message("io", message)
    }
}

impl From<CommitError> for RangeRefusal {
    fn from(error: CommitError) -> Self {
        match error {
            CommitError::Io(message)
            | CommitError::Permission(message)
            | CommitError::Budget(message) => Self::with_message("commit_io", message),
            CommitError::Changed(message) => Self::with_message("changed_during_edit", message),
        }
    }
}

enum SearchResult {
    Unique(usize),
    Missing,
    Ambiguous,
    Exhausted,
}

fn search<'a>(
    candidates: usize,
    mut byte_budget: usize,
    mut candidate: impl FnMut(usize) -> &'a str,
    matches: impl Fn(&str) -> bool,
) -> SearchResult {
    let mut found = None;
    for index in 1..=candidates {
        if index > SEARCH_CANDIDATES {
            return SearchResult::Exhausted;
        }
        let text = candidate(index);
        if text.len() > byte_budget {
            return SearchResult::Exhausted;
        }
        byte_budget -= text.len();
        if matches(text) && found.replace(index).is_some() {
            return SearchResult::Ambiguous;
        }
    }
    found.map_or(SearchResult::Missing, SearchResult::Unique)
}

pub(super) fn verify_source(
    lines: &LineMap<'_>,
    requested: Coordinates,
    proof: &Fingerprint,
) -> Result<Range<usize>, RangeRefusal> {
    let Coordinates { start, end } = requested;
    if start == 0 || start > end {
        return Err(RangeRefusal::new(
            "invalid_range",
            &format!("Invalid source range {start}–{end}. The file has {} lines. Use 1-based inclusive coordinates.", lines.len()),
        ));
    }
    let mismatch = if end > lines.len() {
        "range_out_of_bounds"
    } else if requested.len() != proof.lines {
        "range_line_count_mismatch"
    } else {
        let span = lines.span(requested);
        if range_digest(&lines.text.as_bytes()[span.clone()]) == proof.digest {
            return Ok(span);
        }
        "source_fingerprint_mismatch"
    };

    let result = if proof.lines <= lines.len() {
        search(
            lines.len() - proof.lines + 1,
            SEARCH_BYTES,
            |start| {
                &lines.text[lines.span(Coordinates {
                    start,
                    end: start + (proof.lines - 1),
                })]
            },
            |text| range_digest(text.as_bytes()) == proof.digest,
        )
    } else {
        SearchResult::Missing
    };
    let (search_outcome, diagnosis) = match result {
        SearchResult::Unique(start) => {
            let end = start + (proof.lines - 1);
            return Err(RangeRefusal {
                source_search: Some("range_shifted"),
                ..RangeRefusal::stale("range_shifted", &format!(
                    "Source fingerprint mismatch. The only matching range is {start}–{end}. Make a new call with source.start {start}, source.end {end}, and the original fingerprint. Check any destination anchor separately."
                ), true)
            });
        }
        SearchResult::Missing => ("range_no_match", "No matching block was found."),
        SearchResult::Ambiguous => ("range_ambiguous", "Several blocks match."),
        SearchResult::Exhausted => (
            "range_search_exhausted",
            "The search budget was exhausted before uniqueness could be established.",
        ),
    };
    let context = requested_context(lines, requested);
    let kind = if matches!(result, SearchResult::Missing) {
        mismatch
    } else {
        search_outcome
    };
    Err(RangeRefusal {
        source_search: Some(search_outcome),
        ..RangeRefusal::new(kind, &format!(
            "Source fingerprint mismatch. {diagnosis} The file has {} lines. Check the requested range {start}–{end} and call inspect on the intended range before retrying.{context}",
            lines.len(),
        ))
    })
}

fn requested_context(lines: &LineMap<'_>, requested: Coordinates) -> String {
    let count = lines.len();
    if count == 0 {
        return String::new();
    }
    let mut message = String::from("\nCurrent context:");
    let mut previous = 0;
    for boundary in [requested.start.min(count), requested.end.min(count)] {
        for number in boundary.saturating_sub(1).max(1)..=(boundary + 1).min(count) {
            if number > previous {
                if previous != 0 && number > previous + 1 {
                    message.push_str("\n…");
                }
                let _ = write!(message, "\n{number}: {}", lines.excerpt(number));
                previous = number;
            }
        }
    }
    message
}

pub(super) fn destination_slot(
    lines: &LineMap<'_>,
    destination: &Destination,
) -> Result<usize, RangeRefusal> {
    let before = destination.before;
    let count = lines.len();
    if before == 0 {
        return Err(RangeRefusal::new(
            "invalid_destination",
            &format!(
                "destination.before must be 1-based. The file has {count} lines. Use {} to append.",
                count + 1,
            ),
        ));
    }
    if before > count {
        let append = count + 1;
        let actual = if count == 0 { "" } else { lines.line(count) };
        if before == append && destination.anchor == actual {
            return Ok(lines.starts[count]);
        }
        let boundary = if count == 0 {
            "The file is empty. Append with destination.before 1 and an empty anchor.".to_owned()
        } else {
            format!("The current append boundary is before {append}, guarded by the last line ({count}): {}.", lines.excerpt(count))
        };
        return Err(RangeRefusal::stale("destination_anchor_mismatch", &format!(
            "Destination anchor mismatch at EOF. {boundary} Confirm the destination before retrying."
        ), false));
    }

    if destination.anchor == lines.line(before) {
        return Ok(lines.starts[before - 1]);
    }
    let found = search(
        count,
        SEARCH_BYTES,
        |number| lines.line(number),
        |text| text == destination.anchor,
    );
    let mut message = format!(
        "Destination anchor mismatch at line {before}. Current text: {}.",
        lines.excerpt(before)
    );
    let correction = if let SearchResult::Unique(line) = found {
        let _ = write!(message, " The exact anchor occurs only at line {line}. Confirm it and retry with destination.before {line} and the same anchor.");
        true
    } else {
        message.push_str(" Reread the intended destination and retry with its exact anchor.");
        false
    };
    Err(RangeRefusal::stale(
        "destination_anchor_mismatch",
        &message,
        correction,
    ))
}

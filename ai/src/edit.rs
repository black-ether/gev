//! Exact replacement in one existing file. The caller supplies the pinned base.

mod diagnostic;
mod target;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

const MAX_PAIRS: usize = 32;
const MATCH_LIMIT: usize = 5;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExactEdit {
    path: String,
    #[serde(deserialize_with = "decode_pairs")]
    edits: Vec<Replacement>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replacement {
    old: String,
    new: String,
}

/// The exact bytes validated and committed, available to a subsequent recorder.
#[derive(Debug)]
pub(crate) struct AppliedEdit {
    pub(crate) path: PathBuf,
    pub(crate) before: Vec<u8>,
    pub(crate) after: Vec<u8>,
}

impl ExactEdit {
    pub(crate) fn decode(arguments: &str) -> Result<Self, String> {
        serde_json::from_str::<Object<Self>>(arguments)
            .map(|object| object.0)
            .map_err(|error| {
                let reason = error.to_string();
                let hint = if reason.starts_with("unknown field `old`, expected")
                    || reason.starts_with("unknown field `new`, expected")
                {
                    " Wrap the pair in an \"edits\" array."
                } else if reason.starts_with("unknown field `oldText`")
                    || reason.starts_with("unknown field `old_string`")
                    || reason.starts_with("unknown field `newText`")
                    || reason.starts_with("unknown field `new_string`")
                {
                    " Use \"old\" and \"new\" in each pair."
                } else if reason.starts_with("invalid type: map, expected a sequence") {
                    " \"edits\" must be an array of {old, new} pairs."
                } else {
                    ""
                };
                diagnostic::refusal(&format!("Invalid edit arguments.{hint} {reason}"))
            })
    }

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
        if !(1..=MAX_PAIRS).contains(&self.edits.len()) {
            return Err(diagnostic::refusal(&format!(
                "\"edits\" must contain 1–{MAX_PAIRS} pairs (received {}).",
                self.edits.len()
            )));
        }
        let target = target::Snapshot::read(&self.path, base)?;
        let after = self.replacement_bytes(&target.path, &target.bytes)?;
        target.commit(&after, write, before_recheck)?;
        Ok(AppliedEdit {
            path: target.path,
            before: target.bytes,
            after,
        })
    }

    fn replacement_bytes(&self, path: &Path, bytes: &[u8]) -> Result<Vec<u8>, String> {
        let text = std::str::from_utf8(bytes).map_err(|error| {
            diagnostic::file_refusal(
                path,
                &format!(
                    "Invalid UTF-8 at byte offset {}. Use shell or an encoding-aware editor.",
                    error.valid_up_to()
                ),
            )
        })?;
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
            return Err(diagnostic::validation(path, &normalized, &olds, &failures));
        }
        Ok(splice(text, raw, &spans, &news))
    }
}

// Derived structs accept positional sequences. Require maps while retaining
// serde's duplicate/unknown field checks and streaming JSON decoding.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

fn decode_pairs<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Replacement>, D::Error> {
    Vec::<Object<Replacement>>::deserialize(deserializer)
        .map(|pairs| pairs.into_iter().map(|pair| pair.0).collect())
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

/// Map sorted normalized boundaries back to raw byte boundaries with one
/// forward pass. A CRLF maps to one byte and can never be split by a span.
fn splice(
    text: &str,
    raw: &str,
    spans: &[(Range<usize>, usize)],
    news: &[Cow<'_, str>],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    out.extend_from_slice(&text.as_bytes()[..text.len() - raw.len()]);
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
    let mut last = 0;
    for (span, index) in spans {
        let start = raw_offset(span.start);
        let end = raw_offset(span.end);
        out.extend_from_slice(&raw.as_bytes()[last..start]);
        let mut matched = raw[start..end]
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| {
                if line.ends_with("\r\n") {
                    b"\r\n".as_slice()
                } else {
                    b"\n"
                }
            });
        let mut ending = dominant;
        for line in news[*index].split_inclusive('\n') {
            if let Some(content) = line.strip_suffix('\n') {
                ending = matched.next().unwrap_or(ending);
                out.extend_from_slice(content.as_bytes());
                out.extend_from_slice(ending);
            } else {
                out.extend_from_slice(line.as_bytes());
            }
        }
        last = end;
    }
    out.extend_from_slice(&raw.as_bytes()[last..]);
    out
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

use std::ops::Range;

use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::client::MAX_NATIVE_REASONING_BYTES;

const MAX_SEGMENTS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    Content,
    Reasoning,
    ReasoningDetailText,
}

#[derive(Clone)]
enum Segment {
    Text(Source, Range<usize>),
    Unreadable(&'static str),
    ToolBatch,
}

/// Request-local order, captured before the UI coalesces deltas. Array order
/// orders frames. Segments with the same frame came in one JSON object and
/// have no finer ordering evidence. Text spans are UTF-8 byte ranges in the
/// named sidecar field. The enclosing request identifies its one tool batch.
#[derive(Clone, Default)]
pub(crate) struct Narration {
    segments: Vec<(usize, Segment)>,
    detail_text: String,
    truncated: bool,
}

impl Narration {
    pub(crate) fn frame(
        &mut self,
        reasoning: Range<usize>,
        content: Range<usize>,
        details: &[Value],
        tool_batch: bool,
    ) {
        if self.truncated {
            return;
        }
        let before = self.segments.len();
        let frame = self.segments.last().map_or(0, |(frame, _)| frame + 1);
        let has_reasoning = !reasoning.is_empty();
        if has_reasoning {
            self.segments
                .push((frame, Segment::Text(Source::Reasoning, reasoning)));
        }
        for detail in details {
            let segment = match detail.get("type").and_then(Value::as_str) {
                Some("reasoning.encrypted") => Segment::Unreadable("encrypted"),
                Some(kind @ ("reasoning.text" | "reasoning.summary")) if !has_reasoning => {
                    let key = if kind == "reasoning.text" {
                        "text"
                    } else {
                        "summary"
                    };
                    match detail
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                    {
                        Some(text)
                            if self.detail_text.len() + text.len()
                                <= MAX_NATIVE_REASONING_BYTES =>
                        {
                            let start = self.detail_text.len();
                            self.detail_text.push_str(text);
                            Segment::Text(
                                Source::ReasoningDetailText,
                                start..self.detail_text.len(),
                            )
                        }
                        Some(_) => Segment::Unreadable("size_limit"),
                        None => Segment::Unreadable("missing_text"),
                    }
                }
                _ => continue,
            };
            self.segments.push((frame, segment));
            if self.segments.len() > MAX_SEGMENTS {
                break;
            }
        }
        if !content.is_empty() {
            self.segments
                .push((frame, Segment::Text(Source::Content, content)));
        }
        if tool_batch {
            self.segments.push((frame, Segment::ToolBatch));
        }
        if self.segments.len() == before + 1 && before > 0 {
            let (previous_frame, previous) = &self.segments[before - 1];
            let previous_is_single = before < 2 || self.segments[before - 2].0 != *previous_frame;
            if let (true, Segment::Text(source, range), Segment::Text(next_source, next_range)) =
                (previous_is_single, previous, &self.segments[before].1)
            {
                if source == next_source && range.end == next_range.start {
                    let end = next_range.end;
                    self.segments.pop();
                    if let Some((_, Segment::Text(_, range))) = self.segments.last_mut() {
                        range.end = end;
                    }
                }
            }
        }
        if self.segments.len() > MAX_SEGMENTS {
            self.segments.truncate(MAX_SEGMENTS);
            self.truncated = true;
        }
    }

    pub(super) fn detail_text(&self) -> &str {
        &self.detail_text
    }

    pub(super) fn record(
        &self,
        lengths: [usize; 2],
        redacted: [bool; 3],
        tool_batch: bool,
    ) -> impl Serialize + '_ {
        Recording {
            version: 1,
            segments: Segments {
                order: self,
                lengths,
                redacted,
                tool_batch,
            },
            fidelity: self.truncated.then_some("segment_limit"),
        }
    }
}

#[derive(Serialize)]
struct Recording<'a> {
    version: u8,
    segments: Segments<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fidelity: Option<&'static str>,
}

struct Segments<'a> {
    order: &'a Narration,
    lengths: [usize; 2],
    redacted: [bool; 3],
    tool_batch: bool,
}

#[derive(Serialize)]
struct Entry {
    frame: usize,
    role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<Source>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes: Option<[usize; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fidelity: Option<&'static str>,
}

impl Serialize for Segments<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.order.segments.iter().filter_map(|(frame, segment)| {
            let mut entry = Entry {
                frame: *frame,
                role: "thinking",
                source: None,
                bytes: None,
                fidelity: None,
            };
            match segment {
                Segment::Text(source, range) => {
                    let index = *source as usize;
                    let end = range
                        .end
                        .min(self.lengths.get(index).copied().unwrap_or(usize::MAX));
                    if range.start >= end {
                        return None;
                    }
                    if *source == Source::Content {
                        entry.role = if self.tool_batch {
                            "commentary"
                        } else {
                            "assistant"
                        };
                    }
                    if self.redacted[index] {
                        entry.fidelity = Some("redacted");
                    } else {
                        entry.source = Some(*source);
                        entry.bytes = Some([range.start, end]);
                    }
                }
                Segment::Unreadable(reason) => entry.fidelity = Some(reason),
                Segment::ToolBatch if self.tool_batch => entry.role = "tool_batch",
                Segment::ToolBatch => return None,
            }
            Some(entry)
        }))
    }
}

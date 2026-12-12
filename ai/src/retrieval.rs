//! Retrieval execution for the NEED protocol
//! (A4): resolving a parsed `Need` against the
//! host's current document, producing the labeled
//! chunk that re-enters the conversation.
//!
//! The document itself stays with the host. The
//! engine asks through [`HostDocument`] — plain
//! data in, plain data out — and never sees the
//! host's document model: no section tree, no
//! display state, no file access. The host
//! supplies its live document at fetch time, so
//! results always reflect the document as it is
//! when the fetch runs; nothing is cached or
//! snapshotted beyond the call.
//!
//! Resolution behavior — the three forms'
//! messages, caps and framing — is the panel's
//! original `ai_fetch`, transplanted verbatim
//! behind this seam and pinned by the A4
//! characterization tests.

use super::client::Need;
use super::context::Fetched;

/// One section of the host's document, as plain
/// data: its breadcrumb path in the protocol's
/// spelling (section titles joined with ` > `,
/// without the file name) and its 1-based
/// inclusive line range. The host flattens its
/// own section tree into these entries — in tree
/// order — when the engine asks; how the host
/// represents sections internally is its own
/// business.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SectionEntry {
    /// Breadcrumb path, e.g. `outer > inner`.
    pub path: String,
    /// First line of the section (1-based).
    pub start_line: usize,
    /// Last line of the section (1-based,
    /// inclusive).
    pub end_line: usize,
}

/// The host's current document, as the retrieval
/// protocol needs it — and nothing more. The
/// three capabilities are exactly what the three
/// NEED forms consume: source lines, the section
/// snapshot, and find.
pub trait HostDocument {
    /// The document's source lines, in order
    /// (index 0 is line 1).
    fn source_lines(&self) -> &[String];

    /// The document's sections as plain-data
    /// entries, in tree order. Called only for a
    /// section fetch, and the result is used for
    /// that fetch alone — the host builds it from
    /// its live section tree at call time.
    fn section_entries(&self) -> Vec<SectionEntry>;

    /// Find: the 0-based line index of every
    /// match of `term` in the document, in source
    /// order — one entry per match, so a line
    /// matching three times appears three times
    /// (deduplication is the engine's job, as it
    /// was the panel fetch's).
    fn find_match_lines(&self, term: &str) -> Vec<usize>;
}

/// Resolve a NEED request against the host's
/// current document: exact local text, labeled
/// for the conversation.
pub fn fetch(doc: &dyn HostDocument, need: &Need) -> Fetched {
    let lines = doc.source_lines();
    match need {
        Need::Lines(a, b) => {
            let (lo, hi) = (*a.min(b), *a.max(b));
            let lo = lo.max(1);
            let hi = hi.min(lines.len());
            if lo > hi {
                return Fetched {
                    label: format!("lines {a}–{b}"),
                    line_count: 0,
                    content: format!(
                        "[gev fetched: lines {a}–{b}]\nThat range is outside the file ({} lines).",
                        lines.len()
                    ),
                };
            }
            let chunk: Vec<String> = (lo..=hi)
                .map(|n| format!("{n}: {}", lines[n - 1]))
                .collect();
            Fetched {
                label: format!("lines {lo}–{hi}"),
                line_count: hi - lo + 1,
                content: format!("[gev fetched: lines {lo}–{hi}]\n{}", chunk.join("\n")),
            }
        }
        Need::Section(path) => {
            // All sections, by their breadcrumb path
            // (without the file name — the protocol's
            // spelling).
            let all = doc.section_entries();
            let found = all
                .iter()
                .find(|e| &e.path == path)
                .or_else(|| {
                    let named: Vec<&SectionEntry> = all
                        .iter()
                        .filter(|e| e.path.rsplit(" > ").next() == Some(path.as_str()))
                        .collect();
                    if named.len() == 1 {
                        Some(named[0])
                    } else {
                        None
                    }
                });
            match found {
                Some(s) => {
                    let (a, b) = (s.start_line, s.end_line.max(s.start_line));
                    let chunk: Vec<String> = (a..=b.min(lines.len()))
                        .map(|n| format!("{n}: {}", lines[n - 1]))
                        .collect();
                    Fetched {
                        label: format!("section \"{path}\""),
                        line_count: chunk.len(),
                        content: format!(
                            "[gev fetched: section \"{path}\" (lines {a}–{b})]\n{}",
                            chunk.join("\n")
                        ),
                    }
                }
                None => {
                    let mut listing: Vec<&str> =
                        all.iter().map(|e| e.path.as_str()).collect();
                    listing.truncate(20);
                    Fetched {
                        label: format!("section \"{path}\""),
                        line_count: 0,
                        content: format!(
                            "[gev fetched: section \"{path}\"]\nNo section matches that path. Sections include:\n{}",
                            listing.join("\n")
                        ),
                    }
                }
            }
        }
        Need::Find(term) => {
            let matches = doc.find_match_lines(term);
            let mut seen: Vec<usize> = Vec::new();
            for line in &matches {
                if !seen.contains(line) {
                    seen.push(*line);
                }
            }
            if seen.is_empty() {
                return Fetched {
                    label: format!("find \"{term}\""),
                    line_count: 0,
                    content: format!("[gev fetched: find \"{term}\"]\nNo matches in this file."),
                };
            }
            let total = seen.len();
            let shown = &seen[..total.min(50)];
            let mut chunk: Vec<String> = shown
                .iter()
                .map(|&l| format!("{}: {}", l + 1, lines[l]))
                .collect();
            if total > shown.len() {
                chunk.push(format!("… and {} more matching lines", total - shown.len()));
            }
            Fetched {
                label: format!("find \"{term}\""),
                line_count: shown.len(),
                content: format!("[gev fetched: find \"{term}\"]\n{}", chunk.join("\n")),
            }
        }
    }
}

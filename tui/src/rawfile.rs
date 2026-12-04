//! The file's raw bytes, captured at open for Step 1's
//! section-scoped editing.
//!
//! The outline pipeline hands the viewer *normalized* lines
//! (`rrg::rules::normalize_lines`): the BOM is stripped and
//! every line ending is unified to LF. That is the right
//! shape for display, but a save that joined those lines
//! back would quietly rewrite the whole file — a CRLF file
//! would come back LF end to end and lose its BOM. So at
//! open the viewer also captures the raw facts this module
//! records: whether a BOM was present, and each line's text
//! paired with the ending that line actually had on disk.
//!
//! Editing (the later Step 1 stages) splices in line space
//! and reconstructs the bytes from these facts under
//! Policy B (Jojo, 2026-12-04): untouched lines keep their
//! exact bytes, an edited line keeps the ending it had, and
//! a new line takes the file's dominant ending (see
//! `new_line_ending`). This stage only captures and
//! reconstructs — nothing reads the facts for editing yet —
//! but the round-trip invariant already holds and is the
//! stage's defining test: parse then reconstruct is
//! byte-identical for every file shape.

/// One line's terminator, as it appeared on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// `\n`
    Lf,
    /// `\r\n`
    CrLf,
    /// A lone `\r` (legacy Mac style).
    Cr,
    /// No terminator: the file's final line, when the file
    /// does not end with a newline.
    None,
}

/// The line ending a not-yet-existing file's new lines take
/// (Step 2): the OS convention — CRLF on Windows, LF
/// everywhere else. There are no existing bytes to learn an
/// ending from, so the platform default is synthesised
/// instead; a new file also has no BOM (see
/// `app::Model::create_session`'s synthesised raw facts).
pub fn default_new_file_ending() -> Ending {
    #[cfg(windows)]
    {
        Ending::CrLf
    }
    #[cfg(not(windows))]
    {
        Ending::Lf
    }
}

impl Ending {
    /// The ending's bytes on disk (empty for `None`).
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Ending::Lf => b"\n",
            Ending::CrLf => b"\r\n",
            Ending::Cr => b"\r",
            Ending::None => b"",
        }
    }

    /// Whether the ending actually terminates a line
    /// (false only for `None`).
    pub fn is_real(self) -> bool {
        !matches!(self, Ending::None)
    }
}

/// One line of the raw file: its text (no terminator) and
/// the ending that followed it on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct RawLine {
    pub text: String,
    pub ending: Ending,
}

/// A file's raw-byte facts, captured at open: BOM presence,
/// every line's text and own ending, and a content hash.
///
/// The hash is the library's own `FileOutline.hash` over
/// the same bytes, so the two are directly comparable —
/// that comparability is what the later save path's
/// changed-on-disk guard rests on.
#[derive(Debug, Clone)]
pub struct RawFile {
    /// The file started with a UTF-8 BOM (EF BB BF).
    pub bom: bool,
    pub lines: Vec<RawLine>,
    /// `rrg::rules::fnv1a_hex` of the file's raw bytes.
    pub hash: String,
}

impl RawFile {
    /// Capture the raw facts from a file's bytes.
    ///
    /// Line texts go through `String::from_utf8_lossy` per
    /// segment: parse is only ever used on files the
    /// pipeline already validated as UTF-8, so the lossy
    /// conversion never actually replaces anything — it is
    /// a total function used to keep this one infallible.
    ///
    /// A file ending exactly at an ending produces no
    /// phantom final line, and an empty file has no lines
    /// at all — the same line shape `normalize_lines`
    /// produces for the display side.
    pub fn parse(bytes: &[u8]) -> RawFile {
        let (bom, body) = match bytes.strip_prefix(b"\xef\xbb\xbf") {
            Some(rest) => (true, rest),
            None => (false, bytes),
        };
        let mut lines = Vec::new();
        let mut start = 0usize;
        let mut i = 0usize;
        while i < body.len() {
            let ending = match body[i] {
                b'\r' if i + 1 < body.len() && body[i + 1] == b'\n' => Some((Ending::CrLf, 2)),
                b'\r' => Some((Ending::Cr, 1)),
                b'\n' => Some((Ending::Lf, 1)),
                _ => None,
            };
            match ending {
                Some((ending, len)) => {
                    lines.push(RawLine {
                        text: String::from_utf8_lossy(&body[start..i]).into_owned(),
                        ending,
                    });
                    i += len;
                    start = i;
                }
                None => i += 1,
            }
        }
        if start < body.len() {
            lines.push(RawLine {
                text: String::from_utf8_lossy(&body[start..]).into_owned(),
                ending: Ending::None,
            });
        }
        RawFile {
            bom,
            lines,
            hash: rrg::rules::fnv1a_hex(bytes),
        }
    }

    /// Rebuild the file's bytes from the captured facts:
    /// the BOM, then each line's text and its own ending.
    /// For an unedited capture this is byte-identical to
    /// the bytes `parse` was given.
    pub fn reconstruct(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if self.bom {
            out.extend_from_slice(b"\xef\xbb\xbf");
        }
        for line in &self.lines {
            out.extend_from_slice(line.text.as_bytes());
            out.extend_from_slice(line.ending.bytes());
        }
        out
    }

    /// The file's dominant line ending: the unique
    /// most-frequent real ending. A tie — or no real
    /// endings at all — has no dominant ending (`None`).
    pub fn dominant_ending(&self) -> Option<Ending> {
        let mut counts = [0usize; 3];
        for line in &self.lines {
            match line.ending {
                Ending::Lf => counts[0] += 1,
                Ending::CrLf => counts[1] += 1,
                Ending::Cr => counts[2] += 1,
                Ending::None => {}
            }
        }
        let endings = [Ending::Lf, Ending::CrLf, Ending::Cr];
        let max = counts.iter().copied().max().unwrap_or(0);
        if max == 0 {
            return None;
        }
        let mut winners = counts
            .iter()
            .zip(endings.iter())
            .filter(|(count, _)| **count == max)
            .map(|(_, ending)| *ending);
        let winner = winners.next()?;
        if winners.next().is_some() {
            return None;
        }
        Some(winner)
    }

    /// The ending a newly inserted line should take
    /// (Policy B): the file's dominant ending if it has
    /// one, else the ending of the line above the
    /// insertion point (`above`) when that is real, else
    /// LF.
    pub fn new_line_ending(&self, above: Option<Ending>) -> Ending {
        if let Some(dominant) = self.dominant_ending() {
            return dominant;
        }
        match above {
            Some(ending) if ending.is_real() => ending,
            _ => Ending::Lf,
        }
    }

    /// Whether the file ends with a newline: its last
    /// line's ending is real. False for an empty file.
    pub fn final_newline(&self) -> bool {
        match self.lines.last() {
            Some(line) => line.ending.is_real(),
            None => false,
        }
    }

    /// Replace the 1-based inclusive line range
    /// `[start, end]` with `replacement`, which may be
    /// longer or shorter than the range (the line count
    /// changes freely), then refresh the hash from the
    /// reconstructed bytes.
    pub fn splice(&mut self, start: usize, end: usize, replacement: Vec<RawLine>) {
        self.lines.splice(start - 1..end, replacement);
        self.hash = rrg::rules::fnv1a_hex(&self.reconstruct());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The round-trip invariant on one fixture: parse then
    /// reconstruct is byte-identical, and the captured line
    /// texts are exactly the pipeline's normalized lines
    /// for the same content (the display side and the raw
    /// side agree on what the lines are — only the endings
    /// and BOM differ).
    fn assert_round_trip(bytes: &[u8]) {
        let raw = RawFile::parse(bytes);
        assert_eq!(raw.reconstruct(), bytes, "reconstruction must be byte-identical");
        let text = String::from_utf8_lossy(bytes);
        let expected = rrg::rules::normalize_lines(&text);
        let texts: Vec<&str> = raw.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, expected);
    }

    #[test]
    fn round_trip_is_byte_identical_for_every_file_shape() {
        assert_round_trip(b"a\nb\n"); // LF
        assert_round_trip(b"a\r\nb\r\n"); // CRLF
        assert_round_trip(b"\xef\xbb\xbfa\nb\n"); // BOM + LF
        assert_round_trip(b"\xef\xbb\xbfa\r\nb\r\n"); // BOM + CRLF
        assert_round_trip(b"a\nb"); // no final newline
        assert_round_trip(b"a\rb\r"); // lone CR
        assert_round_trip(b""); // empty
        assert_round_trip(b"a\r\nb\nc\rd\n"); // mixed endings
    }

    #[test]
    fn round_trip_trailing_blank_lines_and_lone_newline() {
        // Trailing blank lines are real lines, not a
        // phantom: `a\n\n\n` is three lines, the last two
        // empty.
        let raw = RawFile::parse(b"a\n\n\n");
        assert_eq!(raw.lines.len(), 3);
        assert_eq!(raw.lines[1].text, "");
        assert_eq!(raw.lines[2].text, "");
        assert!(raw.lines.iter().all(|l| l.ending == Ending::Lf));
        assert_round_trip(b"a\n\n\n");
        // A file that is only a newline is one empty line.
        let raw = RawFile::parse(b"\n");
        assert_eq!(raw.lines.len(), 1);
        assert_eq!(raw.lines[0].text, "");
        assert_eq!(raw.lines[0].ending, Ending::Lf);
        assert_round_trip(b"\n");
        // An empty file has no lines at all.
        assert_eq!(RawFile::parse(b"").lines.len(), 0);
    }

    #[test]
    fn default_new_file_ending_is_the_os_convention() {
        // Step 2: a not-yet-existing file's new lines take
        // CRLF on Windows, LF elsewhere (this VM is Linux,
        // so the LF branch is the one that runs here; the
        // Windows branch is the same cfg by construction).
        #[cfg(windows)]
        assert_eq!(default_new_file_ending(), Ending::CrLf);
        #[cfg(not(windows))]
        assert_eq!(default_new_file_ending(), Ending::Lf);
    }

    #[test]
    fn ending_bytes_and_final_newline() {
        assert_eq!(Ending::Lf.bytes(), b"\n");
        assert_eq!(Ending::CrLf.bytes(), b"\r\n");
        assert_eq!(Ending::Cr.bytes(), b"\r");
        assert_eq!(Ending::None.bytes(), b"");
        assert!(Ending::Lf.is_real());
        assert!(Ending::CrLf.is_real());
        assert!(Ending::Cr.is_real());
        assert!(!Ending::None.is_real());
        assert!(RawFile::parse(b"a\n").final_newline());
        assert!(!RawFile::parse(b"a\nb").final_newline());
        assert!(!RawFile::parse(b"").final_newline());
    }

    #[test]
    fn dominant_ending_on_mixed_fixture() {
        // Two CRLF against one LF: CRLF dominates.
        let raw = RawFile::parse(b"a\r\nb\nc\r\n");
        assert_eq!(raw.dominant_ending(), Some(Ending::CrLf));
    }

    #[test]
    fn dominant_ending_tie_is_none() {
        // One CRLF, one LF: no unique winner.
        let raw = RawFile::parse(b"a\r\nb\n");
        assert_eq!(raw.dominant_ending(), None);
        // No real endings at all is also no dominant ending.
        assert_eq!(RawFile::parse(b"abc").dominant_ending(), None);
        assert_eq!(RawFile::parse(b"").dominant_ending(), None);
    }

    #[test]
    fn policy_b_edited_line_keeps_its_own_ending() {
        // Line 2 is LF inside a CRLF-dominant file. Editing
        // its text (the splice carries the line's ending
        // with it) changes only that line's text — its LF
        // is kept, the CRLF lines around it untouched.
        let mut raw = RawFile::parse(b"fn a() {\r\n    x();\n}\r\n");
        raw.splice(
            2,
            2,
            vec![RawLine {
                text: "    y();".to_string(),
                ending: Ending::Lf,
            }],
        );
        assert_eq!(raw.reconstruct(), b"fn a() {\r\n    y();\n}\r\n");
    }

    #[test]
    fn policy_b_inserted_line_takes_dominant_ending() {
        // A new line inserted into the CRLF-dominant
        // fixture takes the dominant ending, even though
        // the line above it happens to end LF.
        let mut raw = RawFile::parse(b"fn a() {\r\n    x();\n}\r\n");
        let ending = raw.new_line_ending(Some(raw.lines[1].ending));
        assert_eq!(ending, Ending::CrLf);
        let kept = raw.lines[1].clone();
        raw.splice(
            2,
            2,
            vec![
                kept,
                RawLine {
                    text: "    z();".to_string(),
                    ending,
                },
            ],
        );
        assert_eq!(
            raw.reconstruct(),
            b"fn a() {\r\n    x();\n    z();\r\n}\r\n"
        );
    }

    #[test]
    fn unedited_splice_reproduces_the_original_bytes() {
        let bytes = b"fn a() {\r\n    x();\n}\r\n";
        let mut raw = RawFile::parse(bytes);
        let original_hash = raw.hash.clone();
        let own_lines = raw.lines[1..2].to_vec();
        raw.splice(2, 2, own_lines);
        assert_eq!(raw.reconstruct(), bytes);
        assert_eq!(raw.hash, original_hash);
    }

    #[test]
    fn new_line_ending_fallback_chain() {
        // A tied-endings file has no dominant ending, so
        // the rule falls back to the line above's ending
        // when it is real, and to LF when there is none
        // (or it is not real).
        let raw = RawFile::parse(b"a\r\nb\n");
        assert_eq!(raw.dominant_ending(), None);
        assert_eq!(raw.new_line_ending(Some(Ending::Lf)), Ending::Lf);
        assert_eq!(raw.new_line_ending(Some(Ending::CrLf)), Ending::CrLf);
        assert_eq!(raw.new_line_ending(Some(Ending::None)), Ending::Lf);
        assert_eq!(raw.new_line_ending(None), Ending::Lf);
    }
}

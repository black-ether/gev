//! Find: incremental substring search for the viewer.
//!
//! The matching engine is deliberately small — plain
//! substring, no regex, no whole-word — with the
//! smart-case rule the design settled: a query containing
//! any uppercase letter matches case-sensitively; an
//! all-lowercase query matches case-insensitively.
//!
//! Two scopes share the engine: view mode searches the
//! file's lines (matches carry 0-based line indices into
//! the model's line set), edit mode searches the edit
//! buffer's lines (indices into the buffer). A match is a
//! char range within one line; positions are always
//! (line, char column) pairs, and cycling order is source
//! order — line, then column. Matches on one line never
//! overlap: the scan resumes past each match's end.
//!
//! `SearchState` is the viewer's per-session search
//! state (never persisted — see `crate::state` for what
//! is): the query and bar state, plus each scope's match
//! list and current-match index.

use std::time::Instant;

/// One match: the char range `[start, end)` of one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    /// 0-based line index into the searched line set.
    pub line: usize,
    /// Char offset of the match's first char.
    pub start: usize,
    /// Char offset just past the match's last char.
    pub end: usize,
}

/// The smart-case rule: any uppercase letter in the query
/// makes the search case-sensitive.
pub fn case_sensitive(query: &str) -> bool {
    query.chars().any(|c| c.is_uppercase())
}

/// All matches of `query` in `lines`, in source order.
/// An empty query matches nothing.
pub fn find_all(lines: &[&str], query: &str) -> Vec<Match> {
    if query.is_empty() {
        return Vec::new();
    }
    let sensitive = case_sensitive(query);
    let mut out = Vec::new();
    for (line_idx, line) in lines.iter().enumerate() {
        for (start, end) in find_in_line(line, query, sensitive) {
            out.push(Match {
                line: line_idx,
                start,
                end,
            });
        }
    }
    out
}

/// The matches of `query` within one line, as char ranges.
/// The case-insensitive path lowercases the line and the
/// query in parallel, tracking for every lowercased char
/// the original char it came from — lowercasing can
/// change a char's length (in bytes, and occasionally in
/// char count), so byte offsets in the lowered text are
/// mapped back through that table rather than assumed to
/// line up with the original's.
fn find_in_line(line: &str, query: &str, sensitive: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if sensitive {
        // Byte offset of every char boundary, plus the end.
        let mut bounds: Vec<usize> = line.char_indices().map(|(b, _)| b).collect();
        bounds.push(line.len());
        let char_at = |byte: usize| bounds.binary_search(&byte).expect("a char boundary");
        let mut from = 0;
        while let Some(off) = line[from..].find(query) {
            let bs = from + off;
            let be = bs + query.len();
            out.push((char_at(bs), char_at(be)));
            from = be;
        }
        return out;
    }
    let lowered_query: String = query.chars().flat_map(|c| c.to_lowercase()).collect();
    let mut lowered = String::new();
    // Per lowered char: its byte offset in `lowered`, and
    // the original char index it came from. A sentinel
    // entry (the end of both texts) closes the table.
    let mut byte_of: Vec<usize> = Vec::new();
    let mut orig_of: Vec<usize> = Vec::new();
    for (oi, ch) in line.chars().enumerate() {
        for lc in ch.to_lowercase() {
            byte_of.push(lowered.len());
            orig_of.push(oi);
            lowered.push(lc);
        }
    }
    byte_of.push(lowered.len());
    orig_of.push(line.chars().count());
    let char_at = |byte: usize| byte_of.binary_search(&byte).expect("a char boundary");
    let mut from = 0;
    while let Some(off) = lowered[from..].find(&lowered_query) {
        let bs = from + off;
        let be = bs + lowered_query.len();
        let (cs, ce) = (char_at(bs), char_at(be));
        // The end maps to just past the original char
        // that produced the match's LAST lowered char —
        // a match can end inside one char's lowercase
        // expansion (İ → i + combining dot), and the
        // original range must cover that whole char.
        out.push((orig_of[cs], orig_of[ce - 1] + 1));
        from = be;
    }
    out
}

/// The index of the first match at or after the position
/// `(line, col)`, wrapping to the first match when every
/// match lies before it. `None` when there are no matches.
pub fn at_or_after(matches: &[Match], line: usize, col: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    matches
        .iter()
        .position(|m| (m.line, m.start) >= (line, col))
        .or(Some(0))
}

/// The index a stale `current` clamps to after a recompute
/// changed the match list: the same match when it still
/// exists (by position), else the first match at or after
/// its old position, else the last match. `None` when the
/// new list is empty or there was no current.
pub fn clamp_current(matches: &[Match], old: Option<Match>) -> Option<usize> {
    let old = old?;
    if matches.is_empty() {
        return None;
    }
    if let Some(i) = matches.iter().position(|m| *m == old) {
        return Some(i);
    }
    // Not `at_or_after`: clamping must not wrap — a
    // current that fell off the end lands on the last
    // match, not the first.
    matches
        .iter()
        .position(|m| (m.line, m.start) >= (old.line, old.start))
        .or(Some(matches.len() - 1))
}

/// The viewer's search state: one query, two scopes.
///
/// The bar fields describe the search bar (see
/// `crate::app`): while it is open it owns the keys, and
/// `bar_cursor` is the query-editing cursor as a char
/// index into `query`. `anchor` is the position the
/// incremental search measures "first match at or after"
/// from — captured when the bar opens, then advanced to
/// the current match's position whenever a recompute
/// keeps one, so editing the query mid-bar never jumps
/// back to where the bar was opened.
#[derive(Debug, Default)]
pub struct SearchState {
    /// The query text. Empty = no active search.
    pub query: String,
    /// The search bar is rendered and owns the keys.
    pub bar_open: bool,
    /// The query cursor, as a char index into `query`.
    pub bar_cursor: usize,
    /// The incremental-search anchor: a (line, column)
    /// in whichever scope the bar was opened in.
    pub anchor: (usize, usize),
    /// View-mode matches over the file's lines.
    pub matches: Vec<Match>,
    /// Index into `matches` of the current match.
    pub current: Option<usize>,
    /// Edit-mode matches over the edit buffer's lines.
    pub edit_matches: Vec<Match>,
    /// Index into `edit_matches` of the current match.
    pub edit_current: Option<usize>,
    /// The edit buffer version `edit_matches` were
    /// computed for; a newer version makes them stale.
    pub edit_version: u64,
    /// When the buffer was first seen newer than
    /// `edit_version` — the debounce clock for the
    /// find refresh, mirroring the live re-highlight's.
    pub edit_stale_since: Option<Instant>,
}

impl SearchState {
    /// The counter the bar (and the `find: k/N` status)
    /// shows for the active scope: `k/N`, or `no matches`
    /// for a non-empty query with none. Empty when the
    /// query is empty (no search, no counter).
    pub fn counter(&self, edit: bool) -> String {
        if self.query.is_empty() {
            return String::new();
        }
        let (matches, current) = if edit {
            (&self.edit_matches, self.edit_current)
        } else {
            (&self.matches, self.current)
        };
        if matches.is_empty() {
            "no matches".to_string()
        } else {
            format!("{}/{}", current.map_or(0, |i| i + 1), matches.len())
        }
    }

    /// Clear the search entirely (the bar's ✕ button):
    /// query, both scopes' matches, and the bar all go.
    pub fn clear(&mut self) {
        self.query.clear();
        self.bar_open = false;
        self.bar_cursor = 0;
        self.matches.clear();
        self.current = None;
        self.edit_matches.clear();
        self.edit_current = None;
        self.edit_stale_since = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines<'a>(xs: &[&'a str]) -> Vec<&'a str> {
        xs.to_vec()
    }

    #[test]
    fn lowercase_query_matches_case_insensitively() {
        let found = find_all(&lines(&["Alpha beta", "alpha ALPHA"]), "alpha");
        assert_eq!(
            found,
            vec![
                Match { line: 0, start: 0, end: 5 },
                Match { line: 1, start: 0, end: 5 },
                Match { line: 1, start: 6, end: 11 },
            ]
        );
    }

    #[test]
    fn any_uppercase_makes_the_query_case_sensitive() {
        assert!(case_sensitive("Alpha"));
        assert!(case_sensitive("alphA"));
        assert!(!case_sensitive("alpha"));
        assert!(!case_sensitive("123 !"));
        let found = find_all(&lines(&["Alpha alpha ALPHA"]), "Alpha");
        assert_eq!(found, vec![Match { line: 0, start: 0, end: 5 }]);
        // A mixed query is sensitive as a whole.
        let found = find_all(&lines(&["aLpHa alpha"]), "aLpha");
        assert!(found.is_empty());
    }

    #[test]
    fn matches_on_one_line_are_individual_and_non_overlapping() {
        let found = find_all(&lines(&["aaaa"]), "aa");
        assert_eq!(
            found,
            vec![
                Match { line: 0, start: 0, end: 2 },
                Match { line: 0, start: 2, end: 4 },
            ]
        );
        let found = find_all(&lines(&["xax"]), "a");
        assert_eq!(found, vec![Match { line: 0, start: 1, end: 2 }]);
    }

    #[test]
    fn empty_query_and_absent_text_match_nothing() {
        assert!(find_all(&lines(&["abc"]), "").is_empty());
        assert!(find_all(&lines(&["abc"]), "z").is_empty());
        assert!(find_all(&lines(&[]), "a").is_empty());
    }

    #[test]
    fn case_insensitive_match_reports_original_char_offsets() {
        // 'İ' lowercases to two chars ('i' + combining
        // dot): the mapping must still report offsets in
        // the original line's chars.
        let found = find_all(&lines(&["aİb"]), "i");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].start, found[0].end), (1, 2));
        // Tabs and multibyte chars count as one char each.
        let found = find_all(&lines(&["\té alpha"]), "alpha");
        assert_eq!((found[0].start, found[0].end), (3, 8));
    }

    #[test]
    fn at_or_after_wraps_and_clamp_keeps_position() {
        let matches = find_all(&lines(&["a a", "a"]), "a");
        assert_eq!(at_or_after(&matches, 0, 0), Some(0));
        assert_eq!(at_or_after(&matches, 0, 1), Some(1));
        assert_eq!(at_or_after(&matches, 0, 3), Some(2));
        assert_eq!(at_or_after(&matches, 9, 0), Some(0), "wraps to the first");
        assert_eq!(at_or_after(&[], 0, 0), None);
        // Clamp: same position survives; a vanished one
        // lands on the next match, or the last.
        assert_eq!(clamp_current(&matches, Some(matches[1])), Some(1));
        let shrunk = find_all(&lines(&["a a"]), "a");
        assert_eq!(clamp_current(&shrunk, Some(matches[2])), Some(1));
        assert_eq!(clamp_current(&shrunk, None), None);
        assert_eq!(clamp_current(&[], Some(matches[0])), None);
    }
}

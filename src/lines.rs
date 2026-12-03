//! `line` and `find` display. `find` shows the exact matching
//! lines and searches files for a regex, sharing `get`'s rendering
//! style (`  42 | code` lines) with `>` marking the matching lines.
//! `line` renders the file's outline with the requested lines
//! inlined as code under their section (see `output`), so a line
//! is highlighted without leaving the outline view.

use std::collections::HashSet;

/// One requested target: a single line or an inclusive range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineTarget {
    Single(usize),
    Range(usize, usize),
}

impl LineTarget {
    /// Inclusive `(first, last)` line numbers.
    pub fn bounds(self) -> (usize, usize) {
        match self {
            LineTarget::Single(n) => (n, n),
            LineTarget::Range(a, b) => (a, b),
        }
    }
}

/// Parse a line spec: a number (`3`), a range (`10-32`), or
/// comma-separated items (`23,67`, `3,10-12`). Line numbers are
/// 1-based; `0`, a reversed range, and non-numeric input are
/// errors. Duplicate targets are kept (dedup happens when the
/// target set is built).
pub fn parse_line_spec(spec: &str) -> Result<Vec<LineTarget>, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("empty line spec".to_string());
    }
    let mut targets = Vec::new();
    for item in spec.split(',') {
        let item = item.trim();
        if item.is_empty() {
            return Err("empty item in line spec".to_string());
        }
        if let Some((a, b)) = item.split_once('-') {
            let a = parse_line_number(a)?;
            let b = parse_line_number(b)?;
            if a > b {
                return Err(format!("reversed range `{item}`"));
            }
            targets.push(LineTarget::Range(a, b));
        } else {
            targets.push(LineTarget::Single(parse_line_number(item)?));
        }
    }
    Ok(targets)
}

fn parse_line_number(s: &str) -> Result<usize, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("empty line number".to_string());
    }
    match s.parse::<usize>() {
        Ok(0) => Err("line numbers start at 1".to_string()),
        Ok(n) => Ok(n),
        Err(_) => Err(format!("`{s}` is not a line number")),
    }
}

/// Expand targets into the sorted, deduplicated set of requested
/// line numbers.
pub fn target_lines(targets: &[LineTarget]) -> Vec<usize> {
    let mut set: HashSet<usize> = HashSet::new();
    for t in targets {
        let (a, b) = t.bounds();
        for n in a..=b {
            set.insert(n);
        }
    }
    let mut v: Vec<usize> = set.into_iter().collect();
    v.sort_unstable();
    v
}

/// Merge consecutive `targets` (sorted, deduped) into `(lo, hi)`
/// blocks, each line in `1..=total`. Runs that touch (no line
/// between them) merge into one block, so no line is ever printed
/// twice. There is no context: `line` and `find` show exactly the
/// requested / matching lines, nothing extra.
pub fn merge_runs(targets: &[usize], total: usize) -> Vec<(usize, usize)> {
    let mut windows: Vec<(usize, usize)> = Vec::new();
    for &n in targets {
        let lo = n.max(1);
        let hi = n.min(total);
        match windows.last_mut() {
            Some((_, cur_hi)) if lo <= *cur_hi + 1 => {
                *cur_hi = (*cur_hi).max(hi);
            }
            _ => windows.push((lo, hi)),
        }
    }
    windows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_single_range_list_mixed() {
        assert_eq!(parse_line_spec("3").unwrap(), vec![LineTarget::Single(3)]);
        assert_eq!(parse_line_spec("10-32").unwrap(), vec![LineTarget::Range(10, 32)]);
        assert_eq!(
            parse_line_spec("23,67").unwrap(),
            vec![LineTarget::Single(23), LineTarget::Single(67)]
        );
        assert_eq!(
            parse_line_spec("3,10-12").unwrap(),
            vec![LineTarget::Single(3), LineTarget::Range(10, 12)]
        );
        // Whitespace around items is tolerated.
        assert_eq!(
            parse_line_spec(" 3 , 5-6 ").unwrap(),
            vec![LineTarget::Single(3), LineTarget::Range(5, 6)]
        );
    }

    #[test]
    fn spec_rejects_bad_input() {
        assert!(parse_line_spec("").is_err());
        assert!(parse_line_spec("0").is_err());
        assert!(parse_line_spec("32-10").is_err());
        assert!(parse_line_spec("abc").is_err());
        assert!(parse_line_spec("3,").is_err());
        assert!(parse_line_spec("3-").is_err());
        assert!(parse_line_spec("-5").is_err());
    }

    #[test]
    fn runs_merge_touching_targets() {
        // Consecutive targets merge into one block.
        assert_eq!(merge_runs(&[3, 4, 7], 20), vec![(3, 4), (7, 7)]);
        // Touching runs (no line between them) merge.
        assert_eq!(merge_runs(&[1, 2, 5], 20), vec![(1, 2), (5, 5)]);
        // Far apart: separate blocks.
        assert_eq!(merge_runs(&[3, 30], 40), vec![(3, 3), (30, 30)]);
        // Clamped at the file edges.
        assert_eq!(merge_runs(&[1], 3), vec![(1, 1)]);
        assert_eq!(merge_runs(&[3], 3), vec![(3, 3)]);
    }
}

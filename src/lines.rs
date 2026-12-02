//! `line` and `find` display. `find` shows exact matching lines
//! with surrounding context and searches files for a regex,
//! sharing `get`'s rendering style (`  42 | code` lines) with `>`
//! marking the matching lines and `|` marking context lines.
//! `line` renders the file's outline with the requested lines
//! inlined as code under their section (see `output`), so a line
//! is highlighted without leaving the outline view.

use std::collections::HashSet;
use std::path::PathBuf;

/// Default context lines on each side of a shown line, when
/// neither the `--context` flag nor the config file sets one.
pub const DEFAULT_CONTEXT: usize = 2;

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

/// Merge the context windows around `targets` (sorted, deduped)
/// into `(lo, hi)` blocks, each line in `1..=total`. Windows that
/// overlap or touch (no line between them) merge into one block,
/// so no line is ever printed twice.
pub fn merge_windows(targets: &[usize], context: usize, total: usize) -> Vec<(usize, usize)> {
    let mut windows: Vec<(usize, usize)> = Vec::new();
    for &n in targets {
        let lo = n.saturating_sub(context).max(1);
        let hi = (n + context).min(total);
        match windows.last_mut() {
            Some((_, cur_hi)) if lo <= *cur_hi + 1 => {
                *cur_hi = (*cur_hi).max(hi);
            }
            _ => windows.push((lo, hi)),
        }
    }
    windows
}

/// Label for a block's header: the target lines inside the block,
/// consecutive runs collapsed to ranges (`L3`, `L10-12`,
/// `L23, L67`).
pub fn label_for(targets_in_window: &[usize]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut run: Option<(usize, usize)> = None;
    let flush = |run: &mut Option<(usize, usize)>, parts: &mut Vec<String>| {
        if let Some((a, b)) = run.take() {
            if a == b {
                parts.push(format!("L{a}"));
            } else {
                parts.push(format!("L{a}-{b}"));
            }
        }
    };
    for &n in targets_in_window {
        match run {
            Some((a, b)) if n == b + 1 => run = Some((a, n)),
            _ => {
                flush(&mut run, &mut parts);
                run = Some((n, n));
            }
        }
    }
    flush(&mut run, &mut parts);
    parts.join(", ")
}

/// Render one block of lines: a `--- path LABEL ---` header, then
/// the lines `lo..=hi` with `>` on target lines and `|` on
/// context lines. Line numbers are right-aligned to the width of
/// the largest line number in the block. Always ends with a
/// trailing newline.
pub fn render_block(path: &str, label: &str, lines: &[String], lo: usize, hi: usize, targets: &HashSet<usize>) -> String {
    let mut out = String::new();
    out.push_str(&format!("--- {path} {label} ---\n"));
    let width = hi.to_string().len();
    for n in lo..=hi {
        let line = lines.get(n - 1).map(|s| s.as_str()).unwrap_or("");
        let mark = if targets.contains(&n) { '>' } else { '|' };
        out.push_str(&format!("{n:>width$} {mark} {line}\n"));
    }
    out
}

// ---------------------------------------------------------------------
// Config file.
// ---------------------------------------------------------------------

/// Persistent settings from `~/.config/rrg/config.toml` (see
/// README). Unknown keys are ignored; either key may be absent.
#[derive(Debug, Default, serde::Deserialize)]
pub struct RrgConfig {
    pub line_context: Option<usize>,
    pub find_context: Option<usize>,
}

/// Config file path: `$RRG_CONFIG` when set and non-empty, else
/// `$HOME/.config/rrg/config.toml`. `None` when neither resolves
/// (no `$HOME` set).
pub fn config_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("RRG_CONFIG") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config").join("rrg").join("config.toml"))
}

/// Load the config file. A missing file is not an error (defaults
/// apply); an unreadable or unparsable file warns on stderr (as the
/// returned message) and defaults apply instead of failing the run.
pub fn load_config() -> (RrgConfig, Option<String>) {
    match config_path() {
        None => (RrgConfig::default(), None),
        Some(path) => load_config_from(&path),
    }
}

fn load_config_from(path: &std::path::Path) -> (RrgConfig, Option<String>) {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (RrgConfig::default(), None),
        Err(e) => (
            RrgConfig::default(),
            Some(format!("rrg: warning: cannot read config {}: {e}; using defaults", path.display())),
        ),
        Ok(text) => match toml::from_str::<RrgConfig>(&text) {
            Ok(cfg) => (cfg, None),
            Err(e) => (
                RrgConfig::default(),
                Some(format!(
                    "rrg: warning: invalid config {}: {e}; using defaults",
                    path.display()
                )),
            ),
        },
    }
}

/// Context resolution: the `--context` flag wins, then the config
/// value, then the default (2 lines each side).
pub fn resolve_context(flag: Option<usize>, config_value: Option<usize>) -> usize {
    flag.or(config_value).unwrap_or(DEFAULT_CONTEXT)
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
    fn windows_merge_overlap_and_touch() {
        // Context 2: windows [1,5] and [5,9] overlap -> one block.
        assert_eq!(merge_windows(&[3, 7], 2, 20), vec![(1, 9)]);
        // Windows [1,3] and [5,7] touch (line 4 between them would
        // be context either way) -> merged.
        assert_eq!(merge_windows(&[1, 5], 2, 20), vec![(1, 7)]);
        // Far apart: separate blocks.
        assert_eq!(merge_windows(&[3, 30], 2, 40), vec![(1, 5), (28, 32)]);
        // Clamped at the file edges.
        assert_eq!(merge_windows(&[1], 2, 3), vec![(1, 3)]);
        assert_eq!(merge_windows(&[3], 2, 3), vec![(1, 3)]);
    }

    #[test]
    fn labels_collapse_runs() {
        assert_eq!(label_for(&[3]), "L3");
        assert_eq!(label_for(&[10, 11, 12]), "L10-12");
        assert_eq!(label_for(&[23, 67]), "L23, L67");
        assert_eq!(label_for(&[3, 10, 11, 12]), "L3, L10-12");
    }

    #[test]
    fn block_marks_targets_and_aligns() {
        let lines: Vec<String> = (1..=12).map(|n| format!("line {n}")).collect();
        let targets: HashSet<usize> = [3].into_iter().collect();
        let out = render_block("a.rs", "L3", &lines, 1, 5, &targets);
        assert!(out.starts_with("--- a.rs L3 ---\n"), "{out}");
        assert!(out.contains("1 | line 1\n"), "{out}");
        assert!(out.contains("3 > line 3\n"), "{out}");
        // Width follows the largest line number in the block.
        let out = render_block("a.rs", "L12", &lines, 10, 12, &[12].into_iter().collect());
        assert!(out.contains("10 | line 10\n"), "{out}");
        assert!(out.contains("12 > line 12\n"), "{out}");
    }

    #[test]
    fn config_file_parses_and_flag_wins() {
        let dir = std::env::temp_dir().join("rrg-test-config");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "line_context = 5\nfind_context = 0\nunknown_key = 1\n").unwrap();
        let (cfg, warning) = load_config_from(&path);
        assert!(warning.is_none());
        assert_eq!(cfg.line_context, Some(5));
        assert_eq!(cfg.find_context, Some(0));
        assert_eq!(resolve_context(None, cfg.line_context), 5);
        assert_eq!(resolve_context(Some(1), cfg.line_context), 1);
        assert_eq!(resolve_context(None, None), DEFAULT_CONTEXT);
        // Missing file: defaults, no warning.
        let (cfg, warning) = load_config_from(&dir.join("absent.toml"));
        assert!(warning.is_none());
        assert_eq!(cfg.line_context, None);
        // Invalid TOML: defaults plus a warning.
        let bad = dir.join("bad.toml");
        std::fs::write(&bad, "line_context = \"nope\"\n").unwrap();
        let (_, warning) = load_config_from(&bad);
        assert!(warning.unwrap().contains("invalid config"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

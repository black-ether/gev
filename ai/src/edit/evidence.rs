//! Unified evidence derived from the committed byte splices.

use std::fmt::{self, Write as _};
use std::ops::Range;
use std::path::Path;

use super::AppliedEdit;

pub(crate) const DIFF_LIMIT: usize = 1024 * 1024;
const CONTEXT: usize = 3;

pub(crate) struct Evidence {
    pub added_lines: usize,
    pub removed_lines: usize,
    pub diff: Option<String>,
}

fn line_start(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset]
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |start| start + 1)
}

fn line_end(text: &str, offset: usize) -> usize {
    text[offset..]
        .find('\n')
        .map_or(text.len(), |end| offset + end + 1)
}

fn boundary(text: &str, offset: usize) -> bool {
    offset == 0 || text.as_bytes()[offset - 1] == b'\n'
}

pub(super) fn normalized(line: &str) -> (&str, bool) {
    if let Some(content) = line.strip_suffix('\n') {
        (content.strip_suffix('\r').unwrap_or(content), true)
    } else {
        (line, false)
    }
}

fn line_count(text: &str) -> usize {
    count_lines(text.as_bytes())
}

pub(crate) fn count_lines(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&byte| byte == b'\n').count()
        + usize::from(!bytes.is_empty() && !bytes.ends_with(b"\n"))
}

fn write_lines(out: &mut BoundedDiff, prefix: char, text: &str) -> fmt::Result {
    for line in text.split_inclusive('\n') {
        let (content, terminated) = normalized(line);
        writeln!(out, "{prefix}{content}")?;
        if !terminated {
            writeln!(out, "\\ No newline at end of file")?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct BoundedDiff(String);

impl fmt::Write for BoundedDiff {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if text.len() > DIFF_LIMIT - self.0.len() {
            return Err(fmt::Error);
        }
        self.0.push_str(text);
        Ok(())
    }
}

type Change = (Range<usize>, Range<usize>);

impl AppliedEdit {
    pub(crate) fn creation_evidence(&self, supplied_path: &Path) -> Evidence {
        let after = std::str::from_utf8(&self.after).expect("creation produces UTF-8");
        let added_lines = line_count(after);
        let mut out = BoundedDiff::default();
        let mut render_creation = || {
            let shown = super::summary_path(&supplied_path.to_string_lossy());
            writeln!(out, "--- /dev/null\n+++ {shown}")?;
            if added_lines != 0 {
                writeln!(out, "@@ -0,0 +1,{added_lines} @@")?;
                write_lines(&mut out, '+', after)?;
            }
            Ok::<_, fmt::Error>(())
        };
        let diff = render_creation().ok().map(|()| out.0);
        Evidence {
            added_lines,
            removed_lines: 0,
            diff,
        }
    }

    pub(crate) fn evidence(&self, supplied_path: &Path, record: bool) -> Evidence {
        let before = std::str::from_utf8(&self.before).expect("edit was validated as UTF-8");
        let after = std::str::from_utf8(&self.after).expect("edit produces UTF-8");
        let mut changes: Vec<Change> = Vec::with_capacity(self.spans.len());
        let widen = |text: &str, span: &Range<usize>, shared_boundary| {
            line_start(text, span.start)..if shared_boundary {
                span.end
            } else {
                line_end(text, span.end)
            }
        };
        for (old, new) in &self.spans {
            // If only one end is at a line boundary, include the shared
            // suffix up through its first newline on both sides.
            let shared_boundary = boundary(before, old.end) && boundary(after, new.end);
            let old = widen(before, old, shared_boundary);
            let new = widen(after, new, shared_boundary);
            if let Some((prev_old, prev_new)) = changes.last_mut() {
                if old.start <= prev_old.end || new.start <= prev_new.end {
                    prev_old.end = prev_old.end.max(old.end);
                    prev_new.end = prev_new.end.max(new.end);
                    continue;
                }
            }
            changes.push((old, new));
        }
        // A supplied replacement may include unchanged anchoring lines.
        for (old, new) in &mut changes {
            for (a, b) in before[old.clone()]
                .split_inclusive('\n')
                .zip(after[new.clone()].split_inclusive('\n'))
            {
                if normalized(a) != normalized(b) {
                    break;
                }
                old.start += a.len();
                new.start += b.len();
            }
            while old.start < old.end && new.start < new.end {
                let a = line_start(before, old.end - usize::from(boundary(before, old.end)));
                let b = line_start(after, new.end - usize::from(boundary(after, new.end)));
                if normalized(&before[a..old.end]) != normalized(&after[b..new.end]) {
                    break;
                }
                old.end = a;
                new.end = b;
            }
        }
        changes.retain(|(old, new)| !old.is_empty() || !new.is_empty());
        let added_lines = changes
            .iter()
            .map(|(_, new)| line_count(&after[new.clone()]))
            .sum();
        let removed_lines = changes
            .iter()
            .map(|(old, _)| line_count(&before[old.clone()]))
            .sum();
        let diff = if record {
            let mut out = BoundedDiff::default();
            render(&mut out, supplied_path, before, after, &changes)
                .ok()
                .map(|()| out.0)
        } else {
            None
        };
        Evidence {
            added_lines,
            removed_lines,
            diff,
        }
    }
}

fn render(
    out: &mut BoundedDiff,
    supplied_path: &Path,
    before: &str,
    after: &str,
    mut changes: &[Change],
) -> fmt::Result {
    if changes.is_empty() {
        return Ok(());
    }
    let supplied = supplied_path.to_string_lossy();
    let shown = crate::edit::summary_path(&supplied);
    for prefix in ["---", "+++"] {
        writeln!(out, "{prefix} {shown}")?;
    }

    let context = |text: &str, first: usize, last: usize| {
        let mut start = first;
        let mut end = last;
        for _ in 0..CONTEXT {
            if start > 0 {
                start = line_start(text, start - 1);
            }
            end = line_end(text, end);
        }
        start..end
    };
    let mut old_pos = 0;
    let mut new_pos = 0;
    let mut old_lines = 0;
    let mut new_lines = 0;
    while let Some((old, new)) = changes.first() {
        let n = 1 + changes
            .windows(2)
            .take_while(|pair| {
                before[pair[0].0.end..pair[1].0.start]
                    .split_inclusive('\n')
                    .take(2 * CONTEXT + 1)
                    .count()
                    <= 2 * CONTEXT
            })
            .count();
        let (last_old, last_new) = &changes[n - 1];
        let old_range = context(before, old.start, last_old.end);
        let new_range = context(after, new.start, last_new.end);
        old_lines += line_count(&before[old_pos..old_range.start]);
        new_lines += line_count(&after[new_pos..new_range.start]);
        let old_len = line_count(&before[old_range.clone()]);
        let new_len = line_count(&after[new_range.clone()]);
        writeln!(
            out,
            "@@ -{},{} +{},{} @@",
            old_lines + usize::from(old_len > 0),
            old_len,
            new_lines + usize::from(new_len > 0),
            new_len
        )?;
        let mut pos = old_range.start;
        for (old, new) in &changes[..n] {
            write_lines(out, ' ', &before[pos..old.start])?;
            write_lines(out, '-', &before[old.clone()])?;
            write_lines(out, '+', &after[new.clone()])?;
            pos = old.end;
        }
        write_lines(out, ' ', &before[pos..old_range.end])?;
        old_pos = old_range.end;
        new_pos = new_range.end;
        old_lines += old_len;
        new_lines += new_len;
        changes = &changes[n..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{ExactEdit, Replacement};

    #[test]
    fn creation_diff_omits_the_whole_payload_at_the_raw_limit() {
        let edit = AppliedEdit {
            path: "new.txt".into(),
            before: Vec::new(),
            after: b"line\n".repeat(DIFF_LIMIT / 5),
            spans: Vec::new(),
        };
        let evidence = edit.creation_evidence(Path::new("new.txt"));
        assert_eq!(evidence.added_lines, DIFF_LIMIT / 5);
        assert_eq!(evidence.removed_lines, 0);
        assert!(evidence.diff.is_none());
    }


    fn evidence_for(before: &str, old: &str, new: &str, supplied: &Path) -> Evidence {
        let dir = crate::temp::TestDir::new("edit-evidence");
        let path = Path::new("file.txt");
        std::fs::write(dir.join(path), before).unwrap();
        ExactEdit {
            path: path.to_string_lossy().into_owned(),
            edits: vec![Replacement {
                old: old.into(),
                new: new.into(),
            }],
        }
        .apply(Some(&dir))
        .unwrap()
        .evidence(supplied, true)
    }

    fn evidence(before: &str, old: &str, new: &str) -> Evidence {
        evidence_for(before, old, new, Path::new("file.txt"))
    }

    #[test]
    fn headers_use_supplied_path_safely_without_invented_prefixes() {
        let windows = Path::new(r"C:\Users\ncode\file.py");
        let diff = evidence_for("a\nb\n", "b", "B", windows)
            .diff
            .unwrap();
        assert!(
            diff.starts_with(
                "--- C:\\Users\\ncode\\file.py\n+++ C:\\Users\\ncode\\file.py\n@@"
            ),
            "{diff}"
        );
        assert!(!diff.contains("a/C:") && !diff.contains("b/C:"));
        assert!(!diff.contains(r"\\"), "escaped backslashes remain single: {diff}");

        let diff = evidence_for("a\nb\n", "b", "B", Path::new("src/main.rs"))
            .diff
            .unwrap();
        assert!(
            diff.starts_with("--- src/main.rs\n+++ src/main.rs\n@@"),
            "{diff}"
        );

        let diff = evidence_for("a\nb\n", "b", "B", Path::new("bad\npath.rs"))
            .diff
            .unwrap();
        let mut lines = diff.lines();
        assert_eq!(lines.next(), Some(r#"--- "bad\npath.rs""#));
        assert_eq!(lines.next(), Some(r#"+++ "bad\npath.rs""#));
        assert!(lines.next().is_some_and(|line| line.starts_with("@@")));
    }

    #[test]
    fn records_eof_and_zero_count_headers() {
        let diff = evidence("only", "only", "").diff.unwrap();
        assert!(
            diff.ends_with("@@ -1,1 +0,0 @@\n-only\n\\ No newline at end of file\n"),
            "{diff}"
        );
        let diff = evidence("line\r\nlast", "last", "last\n").diff.unwrap();
        assert!(
            diff.ends_with("@@ -1,2 +1,2 @@\n line\n-last\n\\ No newline at end of file\n+last\n"),
            "{diff}"
        );
        let diff = evidence("a\nb\n", "a", "first\na").diff.unwrap();
        assert!(
            diff.ends_with("@@ -1,2 +1,3 @@\n+first\n a\n b\n"),
            "{diff}"
        );
    }

    #[test]
    fn disjoint_splices_merge_only_overlapping_context_windows() {
        let dir = crate::temp::TestDir::new("edit-hunks");
        let path = Path::new("file.txt");
        let before: String = (1..=26).map(|n| format!("line-{n:02}\n")).collect();
        std::fs::write(dir.join(path), before).unwrap();
        let edit = ExactEdit {
            path: "file.txt".into(),
            edits: [
                ("line-04", "changed-04\ninserted"),
                ("line-08", "changed-08"),
                ("line-19\n", ""),
            ]
            .into_iter()
            .map(|(old, new)| Replacement {
                old: old.into(),
                new: new.into(),
            })
            .collect(),
        };
        let evidence = edit.apply(Some(&dir)).unwrap().evidence(path, true);
        assert_eq!((evidence.added_lines, evidence.removed_lines), (3, 3));
        let diff = evidence.diff.unwrap();
        let headers: Vec<_> = diff.lines().filter(|line| line.starts_with("@@")).collect();
        assert_eq!(headers, ["@@ -1,11 +1,12 @@", "@@ -16,7 +17,6 @@"]);
        assert!(diff.contains(" line-07\n-line-08\n+changed-08\n line-09\n"));
        assert!(diff.contains(" line-18\n-line-19\n line-20\n"));
    }

    #[test]
    fn oversized_diff_retains_counts() {
        let large = "x".repeat(DIFF_LIMIT);
        let evidence = evidence("alone\n", "alone", &large);
        assert!(evidence.diff.is_none());
        assert_eq!((evidence.added_lines, evidence.removed_lines), (1, 1));
    }
}

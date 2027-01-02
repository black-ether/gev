//! Worktree snapshots and deltas for observed shell groups.
//!
//! Collection is best-effort. Session captures at shell admission and closes
//! the observation at the next edit or batch drain. An already dirty tracked
//! file can change without affecting its status or numstat, and an untracked
//! file can change without affecting its line count or binary classification.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const FIRST_CHUNK: usize = 8192;
const READ_CHUNK: usize = 8192;

/// How one file differs across a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeClassification {
    Created,
    Modified,
    Deleted,
}

/// Alternate name for [`FileChangeClassification`].
pub type FileChangeKind = FileChangeClassification;

/// How a file change was attributed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeSource {
    #[default]
    ObservedWorktree,
    DirectEdit,
}

/// Direct-edit unified diff evidence prepared for the live display.
/// Available text has already been scrubbed against the session's
/// registered secrets; omitted variants never carry raw content.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectEditDiff {
    /// Scrubbed unified diff text (with `---`/`+++` headers and hunks).
    Available(String),
    /// Secret scrubbing matched content, so the whole diff is withheld.
    Redacted,
    /// The A3 evidence or scrubbed text exceeded the 1 MiB diff ceiling.
    OmittedSize,
    /// The diff cannot be scrubbed safely (for example line-spanning secrets).
    UnsafeToScrub,
}

/// One file's change across a batch, as plain data.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileChange {
    /// Path relative to the repository root.
    pub path: String,
    pub classification: FileChangeClassification,
    pub added_lines: u64,
    pub removed_lines: u64,
    pub binary: bool,
}

#[derive(Debug, Clone)]
enum Entry {
    Tracked {
        change: FileChangeClassification,
        added: u64,
        removed: u64,
        binary: bool,
    },
    Untracked {
        lines: Option<u64>,
        binary: bool,
    },
}

#[derive(Debug, Clone)]
pub(super) struct Snapshot {
    root: PathBuf,
    baseline: Vec<u8>,
    entries: BTreeMap<String, Entry>,
}

/// Why one observation window cannot be reported as a reliable delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unavailable {
    RootChanged,
    BaselineChanged,
}

impl Unavailable {
    pub(super) fn reason(self) -> &'static str {
        match self {
            Self::RootChanged => "root_changed",
            Self::BaselineChanged => "baseline_changed",
        }
    }
}

impl Snapshot {
    /// Capture the repository containing `working_dir`. Returns `None` outside
    /// a worktree, when git is unavailable, or when any git invocation fails.
    pub(super) fn capture(working_dir: &Path) -> Option<Snapshot> {
        let root_bytes = git_output(working_dir, &["rev-parse", "--show-toplevel"])?;
        let root_text = String::from_utf8_lossy(&root_bytes);
        let root_text = root_text.trim_end_matches(['\r', '\n']);
        if root_text.is_empty() {
            return None;
        }
        let root = PathBuf::from(root_text);
        let baseline = git_output(&root, &["rev-parse", "--verify", "HEAD"])?;
        let baseline = baseline.trim_ascii_end().to_vec();

        let status = git_output(
            &root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--no-renames",
            ],
        )?;
        let numstat = git_output(
            &root,
            &["diff", "--numstat", "--no-renames", "-z", "HEAD"],
        )?;

        let mut counts = BTreeMap::new();
        for token in numstat.split(|b| *b == 0).filter(|t| !t.is_empty()) {
            let mut parts = token.splitn(3, |b| *b == b'\t');
            let added = parts.next()?;
            let removed = parts.next()?;
            let path = parts.next()?;
            let path = String::from_utf8_lossy(path).into_owned();
            if path.is_empty() {
                continue;
            }
            let binary = added == b"-" || removed == b"-";
            let added = if binary {
                0
            } else {
                std::str::from_utf8(added).ok()?.parse::<u64>().ok()?
            };
            let removed = if binary {
                0
            } else {
                std::str::from_utf8(removed).ok()?.parse::<u64>().ok()?
            };
            counts.insert(path, (added, removed, binary));
        }

        let mut entries = BTreeMap::new();
        for token in status.split(|b| *b == 0).filter(|t| !t.is_empty()) {
            if token.len() < 3 {
                continue;
            }
            let x = token[0] as char;
            let y = token[1] as char;
            let path = String::from_utf8_lossy(&token[3..]).into_owned();
            if path.is_empty() {
                continue;
            }
            match (x, y) {
                ('?', '?') => {
                    let info = inspect_untracked(&root.join(&path));
                    entries.insert(
                        path,
                        Entry::Untracked {
                            lines: info.lines,
                            binary: info.binary,
                        },
                    );
                }
                ('!', '!') => {}
                _ => {
                    let change = classify_status(x, y);
                    let (added, removed, binary) =
                        counts.get(&path).copied().unwrap_or((0, 0, false));
                    entries.insert(
                        path,
                        Entry::Tracked {
                            change,
                            added,
                            removed,
                            binary,
                        },
                    );
                }
            }
        }
        for (path, (added, removed, binary)) in counts {
            if entries.contains_key(&path) {
                continue;
            }
            entries.insert(
                path,
                Entry::Tracked {
                    change: FileChangeClassification::Modified,
                    added,
                    removed,
                    binary,
                },
            );
        }

        Some(Snapshot {
            root,
            baseline,
            entries,
        })
    }

    /// The difference between this snapshot and an earlier one, expressed as
    /// changes caused in between. A different repository root or comparison
    /// baseline makes the whole window unavailable rather than reporting
    /// baseline transitions as file modifications.
    pub(super) fn changes_since(&self, before: &Snapshot) -> Result<Vec<FileChange>, Unavailable> {
        if self.root != before.root {
            return Err(Unavailable::RootChanged);
        }
        if self.baseline != before.baseline {
            return Err(Unavailable::BaselineChanged);
        }
        let mut paths = BTreeSet::new();
        paths.extend(before.entries.keys().map(String::as_str));
        paths.extend(self.entries.keys().map(String::as_str));
        let mut changes = Vec::new();
        for path in paths {
            let before_entry = before.entries.get(path);
            let after_entry = self.entries.get(path);
            if let Some(change) = delta_entry(path, before_entry, after_entry) {
                changes.push(change);
            }
        }
        Ok(changes)
    }
}

fn classify_status(x: char, y: char) -> FileChangeClassification {
    if x == 'D' || y == 'D' {
        FileChangeClassification::Deleted
    } else if x == 'A' || y == 'A' || x == 'C' || y == 'C' {
        FileChangeClassification::Created
    } else {
        FileChangeClassification::Modified
    }
}

fn git_output(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

struct UntrackedInfo {
    lines: Option<u64>,
    binary: bool,
}

fn inspect_untracked(path: &Path) -> UntrackedInfo {
    let unavailable = UntrackedInfo {
        lines: None,
        binary: false,
    };
    let Ok(mut file) = File::open(path) else {
        return unavailable;
    };
    let mut first = [0u8; FIRST_CHUNK];
    let mut filled = 0usize;
    while filled < first.len() {
        match file.read(&mut first[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return unavailable,
        }
    }
    let chunk = &first[..filled];
    if chunk.contains(&0) {
        return UntrackedInfo {
            lines: None,
            binary: true,
        };
    }
    let mut lines = 0u64;
    let mut last = None;
    count_chunk(chunk, &mut lines, &mut last);
    let mut rest = [0u8; READ_CHUNK];
    loop {
        match file.read(&mut rest) {
            Ok(0) => break,
            Ok(n) => count_chunk(&rest[..n], &mut lines, &mut last),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return unavailable,
        }
    }
    if last.is_some_and(|b| b != b'\n') {
        lines = lines.saturating_add(1);
    }
    UntrackedInfo {
        lines: Some(lines),
        binary: false,
    }
}

fn count_chunk(chunk: &[u8], lines: &mut u64, last: &mut Option<u8>) {
    for &byte in chunk {
        if byte == b'\n' {
            *lines = lines.saturating_add(1);
        }
        *last = Some(byte);
    }
}

fn delta_entry(
    path: &str,
    before: Option<&Entry>,
    after: Option<&Entry>,
) -> Option<FileChange> {
    let (classification, added_lines, removed_lines, binary) = match (before, after) {
        (
            Some(Entry::Tracked {
                change: before_change,
                added: before_added,
                removed: before_removed,
                binary: before_binary,
            }),
            Some(Entry::Tracked {
                change: after_change,
                added: after_added,
                removed: after_removed,
                binary: after_binary,
            }),
        ) => {
            if before_change == after_change
                && before_added == after_added
                && before_removed == after_removed
                && before_binary == after_binary
            {
                return None;
            }
            let (added, removed) = signed_tracked_delta(
                *before_added,
                *before_removed,
                *after_added,
                *after_removed,
            );
            let classification = if *after_change == FileChangeClassification::Deleted
                && *before_change != FileChangeClassification::Deleted
            {
                FileChangeClassification::Deleted
            } else {
                FileChangeClassification::Modified
            };
            (
                classification,
                added,
                removed,
                *before_binary || *after_binary,
            )
        }
        (
            Some(Entry::Tracked {
                change: before_change,
                added: before_added,
                removed: before_removed,
                binary: before_binary,
            }),
            None,
        ) => {
            let (added, removed) =
                signed_tracked_delta(*before_added, *before_removed, 0, 0);
            let classification = if *before_change == FileChangeClassification::Created {
                FileChangeClassification::Deleted
            } else {
                FileChangeClassification::Modified
            };
            (classification, added, removed, *before_binary)
        }
        (
            None,
            Some(Entry::Tracked {
                change,
                added,
                removed,
                binary,
            }),
        ) => (*change, *added, *removed, *binary),
        (None, Some(Entry::Untracked { lines, binary })) => (
            FileChangeClassification::Created,
            lines.unwrap_or(0),
            0,
            *binary,
        ),
        (Some(Entry::Untracked { lines, binary }), None) => (
            FileChangeClassification::Deleted,
            0,
            lines.unwrap_or(0),
            *binary,
        ),
        (
            Some(Entry::Untracked {
                lines: before_lines,
                binary: before_binary,
            }),
            Some(Entry::Untracked {
                lines: after_lines,
                binary: after_binary,
            }),
        ) => {
            let (added, removed, changed) = match (before_lines, after_lines) {
                (Some(b), Some(a)) if a != b => {
                    if a > b {
                        (a - b, 0, true)
                    } else {
                        (0, b - a, true)
                    }
                }
                (Some(b), None) => (0, *b, true),
                (None, Some(a)) => (*a, 0, true),
                (Some(_), Some(_)) | (None, None) => (0, 0, false),
            };
            if !changed || before_binary == after_binary && matches!(
                (before_lines, after_lines),
                (Some(b), Some(a)) if b == a
            ) {
                return None;
            }
            (
                FileChangeClassification::Modified,
                added,
                removed,
                *before_binary || *after_binary,
            )
        }
        (
            Some(Entry::Untracked {
                lines: before_lines,
                binary: before_binary,
            }),
            Some(Entry::Tracked {
                change,
                added,
                removed,
                binary,
            }),
        ) => {
            let (added_lines, removed_lines) = match before_lines {
                Some(b) if *change == FileChangeClassification::Created && *removed == 0 => {
                    if added > b {
                        (added - b, 0)
                    } else if added < b {
                        (0, b - added)
                    } else {
                        (0, 0)
                    }
                }
                _ => (*added, *removed),
            };
            (
                FileChangeClassification::Modified,
                added_lines,
                removed_lines,
                *before_binary || *binary,
            )
        }
        (
            Some(Entry::Tracked {
                change,
                added,
                removed,
                binary,
            }),
            Some(Entry::Untracked {
                lines: after_lines,
                binary: after_binary,
            }),
        ) => {
            let (added_lines, removed_lines) = match after_lines {
                Some(a) if *change == FileChangeClassification::Created && *removed == 0 => {
                    if a > added {
                        (a - added, 0)
                    } else if a < added {
                        (0, added - a)
                    } else {
                        (0, 0)
                    }
                }
                _ => (0, *removed),
            };
            (
                FileChangeClassification::Modified,
                added_lines,
                removed_lines,
                *binary || *after_binary,
            )
        }
        (None, None) => return None,
    };
    Some(FileChange {
        path: path.to_string(),
        classification,
        added_lines,
        removed_lines,
        binary,
    })
}

fn signed_tracked_delta(
    before_added: u64,
    before_removed: u64,
    after_added: u64,
    after_removed: u64,
) -> (u64, u64) {
    let mut added = 0u64;
    let mut removed = 0u64;
    if after_added >= before_added {
        added = added.saturating_add(after_added - before_added);
    } else {
        removed = removed.saturating_add(before_added - after_added);
    }
    if after_removed >= before_removed {
        removed = removed.saturating_add(after_removed - before_removed);
    } else {
        added = added.saturating_add(before_removed - after_removed);
    }
    (added, removed)
}

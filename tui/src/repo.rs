//! Repository metadata for the opened document (L4.3c.1).
//!
//! The editor-side producer of the Git facts a later `gevh`
//! consumer reads through the research recording (and the
//! repository bar presents). Resolution is relative to the
//! opened file — never merely the process working directory —
//! by running the system `git` executable with `-C` at the
//! file's directory and letting Git discover the repository
//! upward. No new dependency is introduced; every command is
//! local and bounded by [`GIT_TIMEOUT`].
//!
//! Metadata is kept strictly separate from the conversation
//! title and the native session identity: this module knows
//! nothing about either.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Upper bound for one `git` invocation. The collection runs on
/// a worker thread, so this bounds the worker (and the eventual
/// result), never interactive input.
pub const GIT_TIMEOUT: Duration = Duration::from_millis(1500);

/// The opened file's Git status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileGitStatus {
    /// The summarized state. `Clean` means tracked with no
    /// staged or work-tree changes ("tracked clean").
    pub state: FileGitState,
    /// The index has a change relative to HEAD (`X` not blank).
    pub staged: bool,
    /// The work tree differs from the index (`Y` not blank).
    pub unstaged: bool,
    /// Raw porcelain index character, when Git reported one.
    pub index: Option<char>,
    /// Raw porcelain work-tree character, when Git reported one.
    pub worktree: Option<char>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileGitState {
    Clean,
    Modified,
    Staged,
    StagedModified,
    Untracked,
    Ignored,
    Unavailable,
}

impl FileGitState {
    pub fn as_str(self) -> &'static str {
        match self {
            FileGitState::Clean => "clean",
            FileGitState::Modified => "modified",
            FileGitState::Staged => "staged",
            FileGitState::StagedModified => "staged_modified",
            FileGitState::Untracked => "untracked",
            FileGitState::Ignored => "ignored",
            FileGitState::Unavailable => "unavailable",
        }
    }

    /// Compact display label for the repository bar.
    pub fn label(self) -> &'static str {
        match self {
            FileGitState::Clean => "Clean",
            FileGitState::Modified => "Modified",
            FileGitState::Staged => "Staged",
            FileGitState::StagedModified => "Staged+Modified",
            FileGitState::Untracked => "Untracked",
            FileGitState::Ignored => "Ignored",
            FileGitState::Unavailable => "Status unavailable",
        }
    }
}

impl FileGitStatus {
    fn unavailable() -> FileGitStatus {
        FileGitStatus {
            state: FileGitState::Unavailable,
            staged: false,
            unstaged: false,
            index: None,
            worktree: None,
        }
    }

    fn clean() -> FileGitStatus {
        FileGitStatus {
            state: FileGitState::Clean,
            staged: false,
            unstaged: false,
            index: None,
            worktree: None,
        }
    }

    fn untracked() -> FileGitStatus {
        FileGitStatus {
            state: FileGitState::Untracked,
            staged: false,
            unstaged: false,
            index: Some('?'),
            worktree: Some('?'),
        }
    }

    fn ignored() -> FileGitStatus {
        FileGitStatus {
            state: FileGitState::Ignored,
            staged: false,
            unstaged: false,
            index: Some('!'),
            worktree: Some('!'),
        }
    }
}

/// The repository facts captured for the opened document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryMetadata {
    /// The process working directory at collection time (an
    /// absolute path string; `/` separators on every platform).
    pub working_dir: Option<String>,
    /// The repository's top-level directory, as Git reports it
    /// (absolute, `/` separators).
    pub root: String,
    /// The repository root's directory name.
    pub name: String,
    /// The current branch; `None` on a detached HEAD.
    pub branch: Option<String>,
    /// True on a detached HEAD.
    pub detached: bool,
    /// The full HEAD commit id; `None` for an unborn branch.
    pub head: Option<String>,
    /// The opened file's Git status.
    pub file_status: FileGitStatus,
}

impl RepositoryMetadata {
    /// The abbreviated HEAD commit id for presentation: the
    /// first seven characters. The full id stays in `head`.
    pub fn short_head(&self) -> Option<String> {
        self.head.as_ref().map(|h| h.chars().take(7).collect())
    }

    /// The branch presentation label: the branch name, or the
    /// detached-head marker when HEAD is detached.
    pub fn branch_label(&self) -> String {
        match &self.branch {
            Some(branch) => branch.clone(),
            None if self.detached => "detached".to_string(),
            None => "unknown".to_string(),
        }
    }

    /// The recording representation: all full paths and commit
    /// ids (never diffs, file contents, remote URLs or
    /// credentials). Optional scalars are explicit `null`s.
    pub fn to_json(&self) -> serde_json::Value {
        let status = &self.file_status;
        serde_json::json!({
            "working_dir": self.working_dir,
            "root": self.root,
            "name": self.name,
            "branch": self.branch,
            "detached": self.detached,
            "head": self.head,
            "file_status": {
                "state": status.state.as_str(),
                "staged": status.staged,
                "unstaged": status.unstaged,
                "index": status.index.map(|c| c.to_string()),
                "worktree": status.worktree.map(|c| c.to_string()),
            },
        })
    }
}

/// The metadata value as recorded: `None` serialises to `null`
/// (outside a repository, or Git unavailable).
pub fn repository_json(metadata: Option<&RepositoryMetadata>) -> serde_json::Value {
    match metadata {
        Some(meta) => meta.to_json(),
        None => serde_json::Value::Null,
    }
}

struct GitResult {
    code: Option<i32>,
    stdout: Vec<u8>,
}

/// Run one local `git` command under `dir`, bounded by
/// [`GIT_TIMEOUT`]. `None` when the executable cannot be
/// spawned, the command does not finish in time, or its
/// output cannot be read.
fn run_git(dir: &Path, args: &[&OsStr]) -> Option<GitResult> {
    run_git_program("git", dir, args)
}

fn run_git_program(program: &str, dir: &Path, args: &[&OsStr]) -> Option<GitResult> {
    let mut cmd = Command::new(program);
    cmd.arg("-C").arg(dir);
    cmd.args(args);
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + GIT_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut stdout = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_end(&mut stdout);
    }
    Some(GitResult {
        code: status.code(),
        stdout,
    })
}

fn git_ok_program(program: &str, dir: &Path, args: &[&str]) -> Option<String> {
    let args_os: Vec<&OsStr> = args.iter().map(|s| OsStr::new(*s)).collect();
    let result = run_git_program(program, dir, &args_os)?;
    if result.code != Some(0) {
        return None;
    }
    Some(String::from_utf8_lossy(&result.stdout).trim().to_string())
}

fn normalize_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// The nearest existing directory at or above `start`, so
/// `git -C` always receives a real directory (a create
/// session's file may not exist yet, and its parent might
/// not either).
fn nearest_existing_dir(start: &Path) -> Option<PathBuf> {
    let mut cur = if start.is_dir() {
        Some(start.to_path_buf())
    } else {
        start.parent().map(Path::to_path_buf)
    };
    while let Some(dir) = cur {
        if dir.is_dir() {
            return Some(dir);
        }
        cur = dir.parent().map(Path::to_path_buf);
    }
    None
}

/// Collect the repository metadata for the opened file at
/// `opened_path`. The repository is resolved relative to the
/// file's own directory (made absolute against the working
/// directory when relative), not merely the process working
/// directory. `None` means no repository / unavailable Git.
pub fn collect(opened_path: &str) -> Option<RepositoryMetadata> {
    collect_with_program("git", opened_path)
}

fn collect_with_program(program: &str, opened_path: &str) -> Option<RepositoryMetadata> {
    let cwd = std::env::current_dir().ok();
    let file_arg = Path::new(opened_path);
    let abs_file: PathBuf = if file_arg.is_absolute() {
        file_arg.to_path_buf()
    } else if let Some(cwd) = &cwd {
        cwd.join(file_arg)
    } else {
        return None;
    };
    let start_dir = if abs_file.is_dir() {
        nearest_existing_dir(&abs_file)?
    } else {
        let parent = abs_file.parent().unwrap_or(&abs_file);
        nearest_existing_dir(parent)?
    };
    let root_raw = git_ok_program(program, &start_dir, &["rev-parse", "--show-toplevel"])?;
    if root_raw.is_empty() {
        return None;
    }
    let root = root_raw.replace('\\', "/");
    let root_path = Path::new(&root);
    let name = root_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| root.clone());

    // Branch: symbolic-ref succeeds for an unborn branch too;
    // its exit status 1 is Git's "detached HEAD" answer.
    let (branch, detached) = match run_git_program(
        program,
        root_path,
        &[
            OsStr::new("symbolic-ref"),
            OsStr::new("--short"),
            OsStr::new("-q"),
            OsStr::new("HEAD"),
        ],
    ) {
        Some(result) if result.code == Some(0) => {
            let name = String::from_utf8_lossy(&result.stdout).trim().to_string();
            (if name.is_empty() { None } else { Some(name) }, false)
        }
        Some(result) if result.code == Some(1) => (None, true),
        _ => (None, false),
    };

    // Full HEAD commit id; absent on an unborn branch.
    let head = git_ok_program(program, root_path, &["rev-parse", "--verify", "-q", "HEAD"])
        .filter(|h| !h.is_empty());

    // The opened file's status, relative to the repository root
    // (passing the absolute supported path keeps path handling
    // outside the shell).
    let abs_file_str = normalize_path(&abs_file);
    let file_status = collect_file_status(root_path, &abs_file_str);

    Some(RepositoryMetadata {
        working_dir: cwd.as_ref().map(|p| normalize_path(p)),
        root,
        name,
        branch,
        detached,
        head,
        file_status,
    })
}

fn run_git_str(dir: &Path, args: &[&str]) -> Option<GitResult> {
    let args_os: Vec<&OsStr> = args.iter().map(|s| OsStr::new(*s)).collect();
    run_git(dir, &args_os)
}

fn collect_file_status(root: &Path, abs_file_str: &str) -> FileGitStatus {
    let result = run_git_str(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored",
            "--",
            abs_file_str,
        ],
    );
    let Some(result) = result else {
        return FileGitStatus::unavailable();
    };
    if result.code != Some(0) {
        return FileGitStatus::unavailable();
    }
    let stdout = String::from_utf8_lossy(&result.stdout);
    let first = stdout.split('\0').find(|s| !s.is_empty());
    match first {
        Some(entry) => parse_porcelain_entry(entry),
        None => {
            // Empty porcelain output: either tracked clean or a
            // path Git does not report (untracked but absent,
            // or ignored without --ignored output). Ask Git
            // which it is.
            let tracked = run_git_str(
                root,
                &[
                    "ls-files",
                    "--error-unmatch",
                    "--",
                    abs_file_str,
                ],
            )
            .is_some_and(|r| r.code == Some(0));
            if tracked {
                FileGitStatus::clean()
            } else if run_git_str(root, &["check-ignore", "-q", "--", abs_file_str])
                .is_some_and(|r| r.code == Some(0))
            {
                FileGitStatus::ignored()
            } else {
                // Untracked (including a create session's not yet
                // existing path inside the repository).
                FileGitStatus::untracked()
            }
        }
    }
}

fn parse_porcelain_entry(entry: &str) -> FileGitStatus {
    let mut chars = entry.chars();
    let x = chars.next();
    let y = chars.next();
    let (Some(x), Some(y)) = (x, y) else {
        return FileGitStatus::unavailable();
    };
    if x == '?' && y == '?' {
        return FileGitStatus::untracked();
    }
    if x == '!' && y == '!' {
        return FileGitStatus::ignored();
    }
    let staged = x != ' ';
    let unstaged = y != ' ';
    let state = match (staged, unstaged) {
        (true, true) => FileGitState::StagedModified,
        (true, false) => FileGitState::Staged,
        (false, true) => FileGitState::Modified,
        (false, false) => FileGitState::Clean,
    };
    FileGitStatus {
        state,
        staged,
        unstaged,
        index: Some(x),
        worktree: Some(y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gev-repo-unit-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .expect("git runs");
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        dir
    }

    /// The path Git reports for a repository root: fully resolved
    /// (symlinks, Windows long names) with `\` normalized to `/`
    /// and any extended-length prefix removed.
    fn canonical_root(path: &Path) -> String {
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let mut norm = normalize_path(&resolved);
        if let Some(unc) = norm.strip_prefix("//?/UNC/") {
            norm = format!("//{unc}");
        } else if let Some(plain) = norm.strip_prefix("//?/") {
            norm = plain.to_string();
        }
        norm
    }

    fn commit(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    /// A child module can compare the JSON shape without any
    /// dependency on the app.
    #[test]
    fn clean_modified_staged_untracked_and_simultaneous_states_are_distinct() {
        let dir = temp_repo("states");
        let sub = dir.join("src");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("a.rs"), "fn a() {}\n").unwrap();
        std::fs::write(dir.join("clean.txt"), "c\n").unwrap();
        commit(&dir, &["add", "."]);
        commit(&dir, &["commit", "-qm", "init"]);

        let clean = collect(dir.join("clean.txt").to_str().unwrap()).unwrap();
        assert_eq!(clean.file_status.state, FileGitState::Clean);
        assert!(!clean.file_status.staged && !clean.file_status.unstaged);
        assert_eq!(clean.name, dir.file_name().unwrap().to_string_lossy());

        // Unstaged modification.
        std::fs::write(dir.join("clean.txt"), "changed\n").unwrap();
        let modified = collect(dir.join("clean.txt").to_str().unwrap()).unwrap();
        assert_eq!(modified.file_status.state, FileGitState::Modified);
        assert!(!modified.file_status.staged && modified.file_status.unstaged);

        // Staged change, then simultaneous staged + unstaged on a.rs.
        std::fs::write(sub.join("a.rs"), "fn a() { 1 }\n").unwrap();
        commit(&dir, &["add", "src/a.rs"]);
        let staged = collect(sub.join("a.rs").to_str().unwrap()).unwrap();
        assert_eq!(staged.file_status.state, FileGitState::Staged);
        assert!(staged.file_status.staged && !staged.file_status.unstaged);
        std::fs::write(sub.join("a.rs"), "fn a() { 2 }\n").unwrap();
        let both = collect(sub.join("a.rs").to_str().unwrap()).unwrap();
        assert_eq!(both.file_status.state, FileGitState::StagedModified);
        assert!(both.file_status.staged && both.file_status.unstaged);
        assert_eq!(both.file_status.index, Some('M'));
        assert_eq!(both.file_status.worktree, Some('M'));

        // Untracked file.
        std::fs::write(dir.join("new.txt"), "n\n").unwrap();
        let untracked = collect(dir.join("new.txt").to_str().unwrap()).unwrap();
        assert_eq!(untracked.file_status.state, FileGitState::Untracked);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The opened file's directory drives discovery, even when
    /// the process working directory is elsewhere.
    #[test]
    fn resolution_is_relative_to_the_opened_file() {
        let dir = temp_repo("relative");
        let expected_root = canonical_root(&dir);
        let nested = dir.join("deep").join("er");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("f.txt"), "x\n").unwrap();
        commit(&dir, &["add", "."]);
        commit(&dir, &["commit", "-qm", "init"]);
        let meta = collect(nested.join("f.txt").to_str().unwrap()).unwrap();
        assert_eq!(meta.root, expected_root);
        assert_eq!(meta.name, dir.file_name().unwrap().to_string_lossy());
        assert_eq!(meta.file_status.state, FileGitState::Clean);

        // A non-repository directory yields None even though the
        // process cwd (this repo) is under Git.
        let outside = std::env::temp_dir().join(format!(
            "gev-repo-outside-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("f.txt"), "x\n").unwrap();
        let outside_file = outside.join("f.txt");
        let got = collect(outside_file.to_str().unwrap());
        assert!(
            got.is_none(),
            "a file outside any repository has no metadata: {got:?}"
        );
        std::fs::remove_dir_all(&outside).ok();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn detached_head_and_unborn_branch_are_graceful() {
        let dir = temp_repo("detached");
        std::fs::write(dir.join("f.txt"), "x\n").unwrap();
        commit(&dir, &["add", "."]);
        commit(&dir, &["commit", "-qm", "init"]);
        commit(&dir, &["checkout", "-q", "--detach", "HEAD"]);
        let meta = collect(dir.join("f.txt").to_str().unwrap()).unwrap();
        assert!(meta.detached);
        assert_eq!(meta.branch, None);
        assert!(meta.head.as_deref().is_some_and(|h| h.len() >= 40));

        // Unborn branch: branch name reported, head absent.
        let unborn = std::env::temp_dir().join(format!(
            "gev-repo-unborn-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&unborn);
        std::fs::create_dir_all(&unborn).unwrap();
        commit(&unborn, &["init", "-q"]);
        std::fs::write(unborn.join("f.txt"), "x\n").unwrap();
        let meta = collect(unborn.join("f.txt").to_str().unwrap()).unwrap();
        assert!(!meta.detached);
        assert!(meta.branch.is_some(), "unborn branch still names its branch");
        assert_eq!(meta.head, None);
        assert_eq!(meta.file_status.state, FileGitState::Untracked);
        std::fs::remove_dir_all(&unborn).ok();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn recording_json_carries_full_paths_and_ids_and_explicit_nulls() {
        let dir = temp_repo("json");
        let expected_root = canonical_root(&dir);
        std::fs::write(dir.join("f.txt"), "x\n").unwrap();
        commit(&dir, &["add", "."]);
        commit(&dir, &["commit", "-qm", "init"]);
        let meta = collect(dir.join("f.txt").to_str().unwrap()).unwrap();
        let json = repository_json(Some(&meta));
        assert_eq!(json["root"], expected_root);
        assert_eq!(json["name"], dir.file_name().unwrap().to_string_lossy().as_ref());
        assert_eq!(json["head"], meta.head.as_deref().unwrap());
        assert_eq!(json["branch"], meta.branch.as_deref().unwrap());
        assert_eq!(json["file_status"]["state"], "clean");
        assert_eq!(json["file_status"]["staged"], false);
        assert_eq!(json["file_status"]["unstaged"], false);
        assert_eq!(json["file_status"]["index"], serde_json::Value::Null);
        assert!(json.get("remote").is_none());
        assert!(repository_json(None).is_null());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unavailable_git_executable_yields_no_metadata() {
        let dir = temp_repo("nogit");
        std::fs::write(dir.join("f.txt"), "x\n").unwrap();
        assert!(
            collect_with_program("definitely-not-a-git-program", dir.join("f.txt").to_str().unwrap())
                .is_none(),
            "a missing git executable is unavailable metadata, not a panic"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

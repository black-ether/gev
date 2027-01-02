//! AGENTS.md project-instruction discovery and system-prompt injection for
//! `gev pro` and `gev session resume`.
//!
//! Discovery walks from the current directory up to the repository root
//! (the directory containing `.git`) or the filesystem root when no
//! repository encloses the cwd, and loads a global `~/.gev/AGENTS.md`
//! first when present. Files load in full, in outer-to-near order, so
//! nearer instructions come later in the prompt and win on conflict.
//! Missing, unreadable and non-UTF-8 files are skipped; discovery never
//! fails a session start. One-shot asks never load AGENTS.md.

use std::path::{Path, PathBuf};

/// One loaded AGENTS.md file with its source path, byte size and content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentFile {
    pub(crate) path: PathBuf,
    pub(crate) bytes: usize,
    pub(crate) content: String,
}

/// Every AGENTS.md file loaded for one session, in injection order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AgentInstructions {
    pub(crate) files: Vec<AgentFile>,
}

impl AgentInstructions {
    pub(crate) fn total_bytes(&self) -> usize {
        self.files.iter().map(|file| file.bytes).sum()
    }

    /// The one stderr line announcing loaded files, or `None` when nothing
    /// loaded.
    pub(crate) fn announce_line(&self) -> Option<String> {
        if self.files.is_empty() {
            return None;
        }
        let files = self.files.len();
        let word = if files == 1 { "file" } else { "files" };
        Some(format!(
            "gev: loaded AGENTS.md ({files} {word}, {})",
            format_size(self.total_bytes())
        ))
    }

    /// The recorded paths and byte sizes (never the content — the request
    /// payload already carries the prompt text).
    pub(crate) fn recording_json(&self) -> serde_json::Value {
        let files: Vec<serde_json::Value> = self
            .files
            .iter()
            .map(|file| {
                serde_json::json!({
                    "path": file.path.to_string_lossy(),
                    "bytes": file.bytes,
                })
            })
            .collect();
        serde_json::json!({
            "files": files,
            "total_bytes": self.total_bytes(),
        })
    }
}

fn format_size(bytes: usize) -> String {
    const KIB: f64 = 1024.0;
    if bytes < 1024 {
        format!("{bytes}b")
    } else if (bytes as f64) < KIB * KIB {
        format!("{:.1}k", bytes as f64 / KIB)
    } else {
        format!("{:.1}M", bytes as f64 / (KIB * KIB))
    }
}

/// Load AGENTS.md files for the current process when the profile's
/// `agents_md` toggle is enabled.
pub(crate) fn load(enabled: bool) -> AgentInstructions {
    if !enabled {
        return AgentInstructions::default();
    }
    let cwd = std::env::current_dir().ok();
    let home = gev_ai::paths::home_dir_with(&crate::prepare::env_get);
    load_from(enabled, cwd.as_deref(), home.as_deref())
}

/// Load AGENTS.md files for an explicit cwd and home directory. An
/// explicit home makes the global file testable and keeps the caller's
/// real `~/.gev/AGENTS.md` out of the fixture.
pub(crate) fn load_from(
    enabled: bool,
    cwd: Option<&Path>,
    home: Option<&Path>,
) -> AgentInstructions {
    if !enabled {
        return AgentInstructions::default();
    }
    let Some(cwd) = cwd else {
        return AgentInstructions::default();
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Some(home) = home {
        paths.push(home.join(".gev").join("AGENTS.md"));
    }
    // Walk up to the repo root (directory containing `.git`) or the
    // filesystem root when no repo encloses the cwd.
    let mut ancestors: Vec<PathBuf> = Vec::new();
    let mut current = Some(cwd.to_path_buf());
    while let Some(dir) = current {
        ancestors.push(dir.clone());
        if dir.join(".git").exists() {
            break;
        }
        current = dir.parent().map(Path::to_path_buf);
    }
    // Outermost first, nearest cwd last.
    ancestors.reverse();
    for dir in ancestors {
        paths.push(dir.join("AGENTS.md"));
    }
    let mut files = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for path in paths {
        if seen.contains(&path) {
            continue;
        }
        // `metadata` follows symlinks, so a symlinked AGENTS.md is read as
        // an ordinary file. Only regular files load; missing entries,
        // directories and unreadable or non-UTF-8 files are skipped.
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(content) = String::from_utf8(bytes) else {
            continue;
        };
        seen.push(path.clone());
        files.push(AgentFile {
            path,
            bytes: content.len(),
            content,
        });
    }
    AgentInstructions { files }
}

/// Append the loaded AGENTS.md files to the host system prompt as one
/// clearly delimited block per file, headed with its source path.
pub(crate) fn system_prompt(host_prompt: &str, instructions: &AgentInstructions) -> String {
    let mut out = host_prompt.to_string();
    for file in &instructions.files {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str("<agents_md path=\"");
        out.push_str(&file.path.to_string_lossy().replace('"', "&quot;"));
        out.push_str("\">\n");
        out.push_str(&file.content);
        if !file.content.is_empty() && !file.content.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("</agents_md>");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gev_ai::temp::TestDir;

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn relative(paths: &[AgentFile], base: &Path) -> Vec<String> {
        paths
            .iter()
            .filter(|file| file.path.starts_with(base))
            .map(|file| {
                file.path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn nested_repo_files_load_root_to_leaf_and_stop_at_repo_root() {
        let dir = TestDir::new("agents-repo-order");
        let outer = dir.join("outer");
        let repo = outer.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src").join("deep")).unwrap();
        write(&outer.join("AGENTS.md"), "outer must not load");
        write(&repo.join("AGENTS.md"), "repo root");
        write(&repo.join("src").join("AGENTS.md"), "src");
        write(&repo.join("src").join("deep").join("AGENTS.md"), "deep");
        let home = dir.join("home");
        let loaded = load_from(true, Some(&repo.join("src").join("deep")), Some(&home));
        assert_eq!(
            relative(&loaded.files, &outer),
            vec![
                "repo/AGENTS.md",
                "repo/src/AGENTS.md",
                "repo/src/deep/AGENTS.md"
            ]
        );
        assert_eq!(loaded.files[0].content, "repo root");
        assert_eq!(loaded.files[2].content, "deep");
        // The outer file above the repo root was not loaded.
        assert!(loaded
            .files
            .iter()
            .all(|file| !file.path.starts_with(&outer) || file.path.starts_with(&repo)));
    }

    #[test]
    fn global_file_loads_first_then_repo_root_to_leaf() {
        let dir = TestDir::new("agents-global-first");
        let home = dir.join("home");
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        write(&home.join(".gev").join("AGENTS.md"), "global");
        write(&repo.join("AGENTS.md"), "root");
        write(&repo.join("leaf").join("AGENTS.md"), "leaf");
        let loaded = load_from(true, Some(&repo.join("leaf")), Some(&home));
        let expected = vec![
            home.join(".gev").join("AGENTS.md"),
            repo.join("AGENTS.md"),
            repo.join("leaf").join("AGENTS.md"),
        ];
        let paths: Vec<PathBuf> = loaded.files.iter().map(|file| file.path.clone()).collect();
        assert_eq!(paths, expected);
        assert_eq!(loaded.files[0].content, "global");
    }

    #[test]
    fn no_repo_walks_to_filesystem_root_in_outer_to_inner_order() {
        let dir = TestDir::new("agents-no-repo");
        let root = dir.join("plain");
        let mid = root.join("a");
        let leaf = mid.join("b");
        std::fs::create_dir_all(&leaf).unwrap();
        write(&root.join("AGENTS.md"), "root");
        write(&mid.join("AGENTS.md"), "mid");
        write(&leaf.join("AGENTS.md"), "leaf");
        let home = dir.join("home");
        let loaded = load_from(true, Some(&leaf), Some(&home));
        // Compare only the fixture tree: a host machine may have a real
        // AGENTS.md above the temp root, and the walk to filesystem root
        // correctly loads it before these fixture files.
        let paths = relative(&loaded.files, &dir);
        assert_eq!(
            paths,
            vec![
                "plain/AGENTS.md",
                "plain/a/AGENTS.md",
                "plain/a/b/AGENTS.md"
            ]
        );
    }

    #[test]
    fn no_agents_md_found_yields_nothing_and_no_announce() {
        let dir = TestDir::new("agents-none");
        let cwd = dir.join("empty");
        std::fs::create_dir_all(cwd.join(".git")).unwrap();
        let home = dir.join("home");
        let loaded = load_from(true, Some(&cwd), Some(&home));
        assert!(loaded.files.is_empty());
        assert_eq!(loaded.announce_line(), None);
    }

    #[test]
    fn non_utf8_and_non_file_entries_are_skipped_without_failing() {
        let dir = TestDir::new("agents-skip");
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("mid").join("AGENTS.md")).unwrap();
        write(&repo.join("AGENTS.md"), "root survives");
        std::fs::write(repo.join("mid").join("AGENTS.md").join("keep"), "x").unwrap();
        std::fs::create_dir_all(repo.join("mid").join("leaf")).unwrap();
        std::fs::write(
            repo.join("mid").join("leaf").join("AGENTS.md"),
            [0xff, 0xfe, 0x00],
        )
        .unwrap();
        let home = dir.join("home");
        let loaded = load_from(true, Some(&repo.join("mid").join("leaf")), Some(&home));
        assert_eq!(relative(&loaded.files, &repo), vec!["AGENTS.md"]);
    }

    #[test]
    fn disabled_toggle_loads_nothing_even_inside_a_repo() {
        let dir = TestDir::new("agents-off");
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        write(&repo.join("AGENTS.md"), "must not load");
        let home = dir.join("home");
        let loaded = load_from(false, Some(&repo), Some(&home));
        assert!(loaded.files.is_empty());
        assert_eq!(loaded.announce_line(), None);
    }

    #[test]
    fn injection_delimiters_include_source_paths_and_preserve_order() {
        let root = AgentFile {
            path: PathBuf::from("/repo/AGENTS.md"),
            bytes: 4,
            content: "root".to_string(),
        };
        let leaf = AgentFile {
            path: PathBuf::from("/repo/sub/AGENTS.md"),
            bytes: 4,
            content: "leaf\n".to_string(),
        };
        let instructions = AgentInstructions {
            files: vec![root, leaf],
        };
        let prompt = system_prompt("HOST", &instructions);
        assert!(prompt.starts_with("HOST\n\n<agents_md path=\"/repo/AGENTS.md\">\n"));
        assert!(prompt.contains("root\n</agents_md>\n\n<agents_md path=\"/repo/sub/AGENTS.md\">"));
        assert!(prompt.contains("leaf\n</agents_md>"));
        let root_at = prompt.find("/repo/AGENTS.md").unwrap();
        let leaf_at = prompt.find("/repo/sub/AGENTS.md").unwrap();
        assert!(root_at < leaf_at, "outer file precedes the nearer file");
        // A bare host prompt is unchanged when nothing loaded.
        assert_eq!(system_prompt("HOST", &AgentInstructions::default()), "HOST");
    }

    #[test]
    fn announce_line_reports_count_and_size() {
        let loaded = AgentInstructions {
            files: vec![
                AgentFile {
                    path: PathBuf::from("/a/AGENTS.md"),
                    bytes: 2048,
                    content: String::new(),
                },
                AgentFile {
                    path: PathBuf::from("/b/AGENTS.md"),
                    bytes: 2048,
                    content: String::new(),
                },
            ],
        };
        let line = loaded.announce_line().unwrap();
        assert!(
            line.starts_with("gev: loaded AGENTS.md (2 files, "),
            "{line}"
        );
        assert!(line.ends_with(')'), "{line}");
        let single = AgentInstructions {
            files: vec![AgentFile {
                path: PathBuf::from("/a/AGENTS.md"),
                bytes: 10,
                content: String::new(),
            }],
        };
        assert!(single
            .announce_line()
            .unwrap()
            .starts_with("gev: loaded AGENTS.md (1 file, "));
    }

    #[test]
    fn profile_toggle_parses_resolves_and_gates_loading() {
        let providers = gev_ai::client::AiProviders::from_toml_str(
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n",
        );
        let slice = gev_ai::aistate::AiSlice::default();
        let dir = TestDir::new("agents-profile");
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        write(&repo.join("AGENTS.md"), "profile instructions");
        let home = dir.join("home");

        let off =
            gev_ai::profile::parse_profile("p", "provider = \"Alpha\"\nagents_md = \"off\"\n")
                .unwrap();
        assert_eq!(off.agents_md, Some(false));
        let cfg = gev_ai::profile::resolve_profile_config(&providers, &slice, &off).unwrap();
        assert!(!cfg.agents_md, "profile off resolves off");
        assert!(load_from(cfg.agents_md, Some(&repo), Some(&home))
            .files
            .is_empty());

        let default_profile =
            gev_ai::profile::parse_profile("p", "provider = \"Alpha\"\n").unwrap();
        assert_eq!(default_profile.agents_md, None);
        let cfg =
            gev_ai::profile::resolve_profile_config(&providers, &slice, &default_profile).unwrap();
        assert!(cfg.agents_md, "omitted agents_md defaults on");
        assert_eq!(
            load_from(cfg.agents_md, Some(&repo), Some(&home))
                .files
                .len(),
            1
        );
        assert!(gev_ai::profile::parse_profile("p", "agents_md = \"maybe\"\n").is_err());
        let on = gev_ai::profile::parse_profile("p", "agents_md = \"on\"\n").unwrap();
        assert_eq!(on.agents_md, Some(true));
    }
}

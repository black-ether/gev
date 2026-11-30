//! CLI shape for `rrg` (see README.md / spec).
//!
//! ```text
//! rrg [OPTIONS] <PATH>... [DEPTH]      # outline
//! rrg get [OPTIONS] <PATH> <ID>...     # fetch sections
//! ```
//!
//! Exit codes: 0 success, 1 partial success (some files failed),
//! 2 usage error. Diagnostics/warnings go to stderr, outline to stdout.
//!
//! P0: parsing + depth-shorthand resolution only. Execution (`run`) is a
//! stub until P1 wires the tiers in.

use std::path::Path;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

/// Tier selection for section extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum TierOpt {
    Auto,
    Treesitter,
    Profile,
    Generic,
}

/// Options shared by the outline command.
#[derive(Debug, Args)]
pub struct OutlineOpts {
    /// Maximum outline depth (default 1; 0 = file header only).
    #[arg(short, long, value_name = "N", default_value_t = 1)]
    pub depth: usize,

    /// Auto-reduce depth so the outline fits within N tokens.
    #[arg(long, value_name = "N")]
    pub max_tokens: Option<usize>,

    /// Maximum signature/description length.
    #[arg(long, value_name = "N", default_value_t = 100)]
    pub sig_len: usize,

    /// Maximum attached-comment length.
    #[arg(long, value_name = "N", default_value_t = 80)]
    pub comment_len: usize,

    /// Emit JSON instead of the text outline.
    #[arg(long)]
    pub json: bool,

    /// Which extraction tier to use.
    #[arg(long, value_enum, default_value_t = TierOpt::Auto)]
    pub tier: TierOpt,

    /// Force a language (e.g. `rust`, `python`) instead of detecting it.
    #[arg(long, value_name = "NAME")]
    pub lang: Option<String>,

    /// Print per-file statistics to stderr.
    #[arg(long)]
    pub stats: bool,
}

/// Options for `rrg get`.
#[derive(Debug, Args)]
pub struct GetOpts {
    /// Print section lines without `NNN | ` prefixes.
    #[arg(long)]
    pub raw: bool,

    /// Add N lines of context before/after each section.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub context: usize,

    /// Warn on stderr if the file changed since this hash was recorded.
    #[arg(long, value_name = "H")]
    pub hash: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Fetch sections by id (prints lines, prefixed with line numbers).
    Get {
        #[command(flatten)]
        opts: GetOpts,
        /// File to read sections from.
        path: String,
        /// Section ids to fetch, in the order given.
        #[arg(required = true)]
        ids: Vec<String>,
    },
}

/// Top-level CLI. Paths are taken as raw strings so the DEPTH positional
/// shorthand can be resolved after parsing (see [`resolve_depth`]).
#[derive(Debug, Parser)]
#[command(name = "rrg", version, about = "Folded, numbered code outlines for small language models")]
pub struct Cli {
    #[command(flatten)]
    pub opts: OutlineOpts,

    /// Files/directories to outline. A trailing bare unsigned integer that
    /// does not exist as a path is treated as DEPTH (shorthand for -d N).
    #[arg(required = false)]
    pub paths: Vec<String>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Result of resolving the trailing-DEPTH shorthand.
#[derive(Debug, PartialEq, Eq)]
pub struct ResolvedPaths {
    pub paths: Vec<String>,
    /// Effective depth: explicit `-d` wins, else the shorthand, else the default.
    pub depth: usize,
}

/// Resolve the DEPTH positional shorthand: if the last path parses as an
/// unsigned integer AND does not exist as a path, it is the depth.
/// An explicit `-d/--depth` always wins over the shorthand.
pub fn resolve_depth(raw_paths: Vec<String>, flag_depth: Option<usize>, default_depth: usize) -> ResolvedPaths {
    if let Some(d) = flag_depth {
        return ResolvedPaths { paths: raw_paths, depth: d };
    }
    let mut paths = raw_paths;
    if let Some(last) = paths.last() {
        if let Ok(d) = last.parse::<usize>() {
            if !Path::new(last).exists() {
                paths.pop();
                return ResolvedPaths { paths, depth: d };
            }
        }
    }
    ResolvedPaths { paths, depth: default_depth }
}

pub fn parse() -> Cli {
    Cli::parse()
}

/// P0 stub: argument parsing works, execution does not yet exist.
/// P1 replaces this with the real outline/get dispatch.
pub fn run(args: Cli) -> anyhow::Result<ExitCode> {
    match args.command {
        Some(Command::Get { .. }) => {
            anyhow::bail!("`rrg get` is not implemented yet (P1)")
        }
        None => {
            let resolved = resolve_depth(args.paths, None, args.opts.depth);
            if resolved.paths.is_empty() {
                anyhow::bail!("usage: rrg [OPTIONS] <PATH>... [DEPTH] | rrg get [OPTIONS] <PATH> <ID>...")
            }
            anyhow::bail!(
                "outline for {:?} (depth {}) is not implemented yet (P1)",
                resolved.paths,
                resolved.depth
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_shorthand_numeric_last_arg() {
        let r = resolve_depth(vec!["src/main.rs".into(), "3".into()], None, 1);
        assert_eq!(r.paths, vec!["src/main.rs"]);
        assert_eq!(r.depth, 3);
    }

    #[test]
    fn depth_shorthand_ignored_when_path_exists() {
        // "0" as a directory name is contrived; use the repo root itself:
        // a numeric string that exists as a path must stay a path.
        // (No numeric path exists in the fixture set, so use a temp dir.)
        let dir = std::env::temp_dir().join("rrg-test-depth-42");
        std::fs::create_dir_all(&dir).unwrap();
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let r = resolve_depth(vec![name.clone()], None, 1);
        assert_eq!(r.paths, vec![name]);
        assert_eq!(r.depth, 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn explicit_depth_flag_wins_over_shorthand() {
        let r = resolve_depth(vec!["a.rs".into(), "3".into()], Some(2), 1);
        assert_eq!(r.paths, vec!["a.rs", "3"]);
        assert_eq!(r.depth, 2);
    }

    #[test]
    fn no_shorthand_without_numeric_tail() {
        let r = resolve_depth(vec!["a.rs".into(), "b.rs".into()], None, 1);
        assert_eq!(r.paths, vec!["a.rs", "b.rs"]);
        assert_eq!(r.depth, 1);
    }
}

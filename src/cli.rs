//! CLI shape for `rrg` (see README.md / spec).
//!
//! ```text
//! rrg [OPTIONS] <PATH>... [DEPTH]      # outline
//! rrg get [OPTIONS] <PATH> <ID>...     # fetch sections
//! rrg line [OPTIONS] <SPEC> <PATH>     # show exact lines with context
//! rrg find [OPTIONS] <PATTERN> <PATH>  # search for a regex with context
//! ```
//!
//! Exit codes: 0 success, 1 partial success (some files failed /
//! some ids unknown), 2 usage error. Diagnostics/warnings go to
//! stderr, outline to stdout.
//!
//! P1: full outline + `get` implementation on the generic tier.
//! `--tier treesitter|profile` print a not-yet-implemented notice
//! and fall back to generic; the tree-sitter mapping lands in P2.

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use clap::{Args, Parser, Subcommand};
use ignore::{DirEntry, WalkBuilder};
use rayon::prelude::*;

use crate::detect::{detect_with_content, from_name, Detected};
use crate::model::{FileOutline, Section, Stats, Tier};
use crate::output::{
    render_outline_json, render_outline_text, render_stats_line, render_stats_total, RenderOpts,
};
use crate::rules::{fnv1a_hex, normalize_lines};
use crate::tier3::{outline_generic, Tier3Options};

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
    #[arg(short, long, value_name = "N")]
    pub depth: Option<usize>,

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

    /// Render the outline as an ID-free tree instead of the numbered
    /// format. Tree mode is the reading view; the default numbered
    /// format keeps ids so `rrg get` can address sections. Ignored
    /// when --json is set (JSON wins).
    #[arg(long)]
    pub tree: bool,

    /// Show comments as their own sections instead of attaching
    /// them to the following declaration. With the flag on, a
    /// comment is either a section or an annotation, never both:
    /// doc comments become `comment` sections and items lose their
    /// trailing `// ...` notes. The default attaches comments to
    /// the item below them. Applies to the tree-sitter and profile
    /// tiers; the generic fallback keeps its leading-comment
    /// annotation (see ASSUMPTIONS.md).
    #[arg(long)]
    pub standalone_comments: bool,

    /// Show section ids (`[N]`) in the text outline. Off by
    /// default: the range-first layout reads like the
    /// comment-section script, and ids are only needed when
    /// addressing sections with `rrg get`. Ignored when --json is
    /// set (JSON carries ids) and when --tree is set (tree mode is
    /// already ID-free).
    #[arg(long)]
    pub ids: bool,

    /// Drop comments from the outline entirely: no trailing
    /// `// ...` annotation on items, and no `comment` sections for
    /// unattached comment blocks. The outline shows code structure
    /// only, like codecore's, so the two can be compared
    /// head-to-head on structure alone. Comment lines are treated
    /// as blank for gap purposes (they do not become gap leaves).
    /// Applies to the tree-sitter and profile tiers; the generic
    /// fallback keeps its leading-comment annotation.
    #[arg(long)]
    pub no_comments: bool,

    /// Which extraction tier to use.
    #[arg(long, value_enum, default_value_t = TierOpt::Auto)]
    pub tier: TierOpt,

    /// Directory of extra TOML profiles (overrides embedded and
    /// `~/.config/rrg/profiles/` profiles by id).
    #[arg(long, value_name = "DIR")]
    pub profile_dir: Option<std::path::PathBuf>,

    /// Force a language (e.g. `rust`, `python`) instead of detecting it.
    #[arg(long, value_name = "NAME")]
    pub lang: Option<String>,

    /// Print per-file statistics to stderr.
    #[arg(long)]
    pub stats: bool,

    /// Skip files larger than N bytes (default 2000000 = 2 MB).
    #[arg(long, value_name = "N", default_value_t = crate::model::defaults::MAX_FILE_BYTES)]
    pub max_file_bytes: usize,

    /// Split leaf sections longer than N lines (default 150).
    #[arg(long, value_name = "N", default_value_t = 150)]
    pub max_section_lines: usize,

    /// Merge runs of at least N consecutive one-line same-kind sections (default 4).
    #[arg(long, value_name = "N", default_value_t = 4)]
    pub merge_min: usize,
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

/// Options shared by `rrg line` and `rrg find`: context lines
/// around shown lines, and `--showrest`.
#[derive(Debug, Args)]
pub struct FocusOpts {
    /// Lines of context before/after each shown line (default 2;
    /// overrides `line_context` / `find_context` in
    /// ~/.config/rrg/config.toml — see README).
    #[arg(long, value_name = "N")]
    pub context: Option<usize>,

    /// Also show the rest of the file folded at root level: the
    /// depth-1 outline, with the section containing the shown
    /// lines marked ` *`.
    #[arg(long)]
    pub showrest: bool,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Fetch sections by id (prints lines, prefixed with line numbers).
    Get {
        #[command(flatten)]
        opts: GetOpts,
        /// File to read sections from.
        path: String,
        /// Section ids to fetch, in the order given. May be empty at
        /// the clap level when the path itself carries an id
        /// (`file.rs#12`); `run_get` validates that at least one id
        /// was supplied in total.
        ids: Vec<String>,
    },
    /// Show exact lines with surrounding context.
    Line {
        #[command(flatten)]
        opts: FocusOpts,
        /// Line spec: a number, a range `A-B`, or comma-separated
        /// items (`3,10-12`).
        spec: String,
        /// File to read lines from.
        path: String,
    },
    /// Search a file or directory for a regex, showing matches
    /// with surrounding context.
    Find {
        #[command(flatten)]
        opts: FocusOpts,
        /// Match the pattern literally instead of as a regex.
        #[arg(long, short = 'F')]
        fixed_strings: bool,
        /// Regex pattern to search for.
        pattern: String,
        /// File or directory to search.
        path: String,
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

/// Print text to stdout. A closed downstream pipe (`rrg … | head`)
/// exits quietly instead of panicking on EPIPE the way `print!`
/// does.
fn print_stdout(text: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    if out.write_all(text.as_bytes()).is_err() {
        std::process::exit(0);
    }
    let _ = out.flush();
}

/// Dispatch: outline (default), `get`, `line`, or `find`.
pub fn run(args: Cli) -> ExitCode {
    match args.command {
        Some(Command::Get { opts, path, ids }) => run_get(&args.opts, opts, path, ids),
        Some(Command::Line { opts, spec, path }) => run_line(&args.opts, opts, spec, path),
        Some(Command::Find { opts, fixed_strings, pattern, path }) => {
            run_find(&args.opts, opts, fixed_strings, pattern, path)
        }
        None => run_outline(args),
    }
}

// ---------------------------------------------------------------------
// File loading.
// ---------------------------------------------------------------------

/// What happened when a single file was processed.
enum FileOutcome {
    /// Outlined successfully; the note (if any) explains a
    /// per-file tier fallback (`--tier treesitter` on a language
    /// with no grammar). The lines are the file's normalized
    /// source lines, carried for renderers that need them (the
    /// tree renderer expands leaf sections into statements).
    Outlined(FileOutline, Option<String>, Vec<String>),
    /// Skipped with a notice (binary, over size limit). Not a failure.
    Skipped(String),
    /// Failed with a reason. Counts toward exit code 1.
    Failed(String),
}

/// Why a file could not be loaded (before outlining).
enum LoadError {
    Failed(String),
    Skipped(String),
}

/// Read a file's bytes (memory-mapped above 64 KiB, plain read
/// below), enforcing the size limit and the binary (NUL) check.
/// Returns the raw bytes and the lossily decoded text.
fn load_text_file(display: &str, max_bytes: usize) -> Result<(Vec<u8>, String), LoadError> {
    let path = Path::new(display);
    let md = std::fs::metadata(path).map_err(|e| LoadError::Failed(format!("cannot read file: {e}")))?;
    if md.is_dir() {
        return Err(LoadError::Failed("is a directory".to_string()));
    }
    let size = md.len() as usize;
    if size > max_bytes {
        return Err(LoadError::Skipped(format!(
            "NOTICE {display} skipped: file is {size} bytes, over --max-file-bytes {max_bytes}"
        )));
    }
    let bytes = read_bytes(path, size).map_err(|e| LoadError::Failed(format!("cannot read file: {e}")))?;
    if memchr::memchr(0, &bytes).is_some() {
        return Err(LoadError::Skipped(format!(
            "NOTICE {display} skipped: binary file (contains NUL bytes)"
        )));
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok((bytes, text))
}

fn read_bytes(path: &Path, size: usize) -> std::io::Result<Vec<u8>> {
    if size > 64 * 1024 {
        if let Ok(file) = File::open(path) {
            // Memory-map large files; fall back to a plain read when
            // mapping fails (empty files, odd filesystems).
            if let Ok(mmap) = unsafe { memmap2::Mmap::map(&file) } {
                return Ok(mmap.to_vec());
            }
        }
    }
    let mut buf = Vec::with_capacity(size);
    File::open(path)?.read_to_end(&mut buf)?;
    Ok(buf)
}

/// Outline already-loaded file content, resolving the tier:
///
/// * `--tier auto` (default): tree-sitter when a grammar is linked
///   for the language, the TOML profile tier when a profile exists,
///   else generic.
/// * `--tier treesitter`: tree-sitter, falling back to the profile
///   tier when a profile exists, else generic (noted once per run).
/// * `--tier profile`: the profile tier, falling back to generic
///   with a note when no profile matches the language.
/// * `--tier generic`: always generic.
///
/// A tree-sitter health-check fallback (error share, no sections,
/// parse timeout) first tries the profile tier when a profile
/// exists for the file's language, and only then keeps the generic
/// fallback. Panics inside a tier are isolated per file (spec:
/// never crash). Returns the outline plus the per-file fallback
/// note, if any.
fn outline_loaded(
    display: &str,
    bytes: &[u8],
    text: &str,
    opts: &OutlineOpts,
    profiles: &crate::tier2::LazyProfiles,
) -> (FileOutline, Option<String>, Vec<String>) {
    let detected: Detected = crate::timing::span("detect", || match &opts.lang {
        Some(name) => from_name(name),
        None => detect_with_content(display, text),
    });
    let lines = crate::timing::span("normalize", || normalize_lines(text));
    let t3opts = Tier3Options {
        lang: detected.lang.clone(),
        max_section_lines: opts.max_section_lines,
        merge_run_min: opts.merge_min,
    };
    let t1opts = crate::tier1::Tier1Options {
        lang: detected.lang.clone(),
        max_section_lines: opts.max_section_lines,
        merge_run_min: opts.merge_min,
        standalone_comments: opts.standalone_comments,
        no_comments: opts.no_comments,
        ..crate::tier1::Tier1Options::default()
    };
    let t2opts = crate::tier2::Tier2Options {
        lang: detected.lang.clone(),
        max_section_lines: opts.max_section_lines,
        merge_run_min: opts.merge_min,
        standalone_comments: opts.standalone_comments,
        no_comments: opts.no_comments,
    };
    // The profile for this file is resolved lazily (P4): looking
    // it up loads the whole profile set (~10 ms), so it happens
    // only inside `try_profile`, never for a run that stays on
    // tier 1 or generic.
    let has_grammar = crate::tier1::has_grammar(&detected.lang);
    let use_treesitter = matches!(opts.tier, TierOpt::Auto | TierOpt::Treesitter) && has_grammar;
    let started = Instant::now();

    // Generic tier, panic-isolated.
    let generic = |note: Option<String>| -> (Vec<Section>, usize, usize, Tier, usize, Option<String>) {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| outline_generic(text, &t3opts))) {
            Ok(o) => (o.sections, o.splits, o.merges, Tier::Generic, 0, note),
            Err(_) => (Vec::new(), 0, 0, Tier::Generic, 0, note),
        }
    };
    // Profile tier, panic-isolated. `None` when there is no profile
    // or the tier panicked (the caller then falls back to generic).
    // Resolving the profile here is what loads the profile set
    // (see `LazyProfiles`): a tier-1 success never reaches this.
    let try_profile = |note: Option<String>| -> Option<(Vec<Section>, usize, usize, Tier, usize, Option<String>)> {
        let p = profiles
            .get()
            .for_lang(&detected.lang)
            .or_else(|| profiles.get().for_path(display))?;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::tier2::outline_profile(text, &p, &t2opts)
        })) {
            Ok(t2) => Some((t2.sections, t2.splits, t2.merges, t2.tier, 0, note)),
            Err(_) => None,
        }
    };

    let (sections, splits, merges, tier, error_lines, note) = crate::timing::span("tier", || if use_treesitter {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::tier1::outline_treesitter(text, &t1opts)
        })) {
            Ok(o) if !o.fallback => (o.sections, o.splits, o.merges, o.tier, o.error_region_lines, None),
            Ok(o) => {
                // Tier-1 health-check fallback: prefer tier 2 when
                // a profile exists for this language.
                match try_profile(None) {
                    Some(t2) if t2.3 == Tier::Profile => t2,
                    _ => (o.sections, o.splits, o.merges, o.tier, o.error_region_lines, None),
                }
            }
            Err(_) => generic(None),
        }
    } else if opts.tier == TierOpt::Generic {
        generic(None)
    } else if let Some(t2) = try_profile(if opts.tier == TierOpt::Treesitter {
        Some(format!(
            "rrg: note: tier 'treesitter' has no grammar for '{}'; falling back to profile",
            detected.lang
        ))
    } else {
        None
    }) {
        t2
    } else {
        let note = match opts.tier {
            TierOpt::Profile => Some(format!(
                "rrg: note: tier 'profile' has no profile for '{}'; falling back to generic",
                detected.lang
            )),
            TierOpt::Treesitter => Some(format!(
                "rrg: note: tier 'treesitter' has no grammar for '{}'; falling back to generic",
                detected.lang
            )),
            _ => None,
        };
        generic(note)
    });
    let parse_ms = started.elapsed().as_secs_f64() * 1000.0;
    let stats = crate::timing::span("stats", || {
        Stats::compute(&sections, &lines, splits, merges, tier, error_lines, parse_ms)
    });
    (
        FileOutline {
            path: display.to_string(),
            lang: detected.lang,
            total_lines: lines.len(),
            tier,
            hash: fnv1a_hex(bytes),
            sections,
            stats,
        },
        note,
        lines,
    )
}

/// Process one file end to end (load + outline). The outlining
/// step is panic-isolated as a whole: a panic anywhere in a tier,
/// stats computation or rendering of one file reports
/// `ERROR path …` for that file instead of aborting the run (the
/// tier calls are individually isolated too; this is the outer
/// net for code between/after them, e.g. `Stats::compute`).
fn process_file(display: &str, opts: &OutlineOpts, profiles: &crate::tier2::LazyProfiles) -> FileOutcome {
    match crate::timing::span("load", || load_text_file(display, opts.max_file_bytes)) {
        Ok((bytes, text)) => {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                outline_loaded(display, &bytes, &text, opts, profiles)
            })) {
                Ok((outline, note, lines)) => FileOutcome::Outlined(outline, note, lines),
                Err(_) => FileOutcome::Failed(
                    "internal error while outlining (isolated; other files continue)".to_string(),
                ),
            }
        }
        Err(LoadError::Skipped(notice)) => FileOutcome::Skipped(notice),
        Err(LoadError::Failed(reason)) => FileOutcome::Failed(reason),
    }
}

// ---------------------------------------------------------------------
// Directory walking.
// ---------------------------------------------------------------------

/// Collect the files for the outline command: direct file args pass
/// through; directories are walked recursively (gitignore-respecting,
/// deterministic sorted order). Returns `(files, errors)` where
/// errors are already-formatted `ERROR …` lines for stderr.
fn collect_files(inputs: &[String]) -> (Vec<String>, Vec<String>) {
    let mut files: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for input in inputs {
        let path = Path::new(input);
        match std::fs::symlink_metadata(path) {
            Err(_) => {
                errors.push(format!("ERROR {input} not found"));
            }
            Ok(md) if md.is_dir() => {
                walk_dir(path, &mut files, &mut errors);
            }
            Ok(_) => {
                files.push(input.clone());
            }
        }
    }
    (files, errors)
}

/// Identity for a directory, used by the symlink-loop guard: the
/// canonical path. Symlinks, `.`/`..`, and Windows junctions all
/// resolve to one spelling, so reaching the same directory twice
/// means a loop. Deliberately portable: the stable `MetadataExt`
/// file-identity APIs are Unix-only — on Windows
/// `volume_serial_number`/`file_index` still need nightly
/// (`windows_by_handle`), so there is no stable std file id there.
fn dir_key(entry: &DirEntry) -> Option<PathBuf> {
    entry.path().canonicalize().ok()
}

/// Walk one directory with the `ignore` crate: respects .gitignore,
/// skips hidden files, deterministic order. A visited-directory guard
/// keeps symlink loops from hanging the walk even if a symlinked
/// directory is ever followed.
fn walk_dir(dir: &Path, files: &mut Vec<String>, errors: &mut Vec<String>) {
    let seen: Arc<Mutex<HashSet<PathBuf>>> = Arc::new(Mutex::new(HashSet::new()));
    let seen_filter = Arc::clone(&seen);
    let mut builder = WalkBuilder::new(dir);
    builder
        .require_git(false)
        .sort_by_file_path(|a, b| a.cmp(b))
        .filter_entry(move |entry: &DirEntry| {
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if !is_dir {
                return true;
            }
            if let Some(key) = dir_key(entry) {
                let mut guard = seen_filter.lock().unwrap_or_else(|p| p.into_inner());
                if guard.contains(&key) {
                    return false;
                }
                guard.insert(key);
            }
            true
        });
    for entry in builder.build() {
        match entry {
            Ok(e) => {
                if e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    files.push(e.path().to_string_lossy().into_owned());
                }
            }
            Err(err) => {
                // `ignore::Error`'s Display already carries the path
                // for path-bearing variants.
                errors.push(format!("ERROR {err}"));
            }
        }
    }
}

// ---------------------------------------------------------------------
// Outline command.
// ---------------------------------------------------------------------

fn run_outline(args: Cli) -> ExitCode {
    let _total = crate::timing::Span::new("run-outline");
    let resolved = resolve_depth(args.paths, args.opts.depth, 1);
    if resolved.paths.is_empty() {
        eprintln!("rrg: usage: rrg [OPTIONS] <PATH>... [DEPTH] | rrg get [OPTIONS] <PATH> <ID>...");
        return ExitCode::from(2);
    }
    // Profiles load lazily (P4): constructing the set here would
    // pay ~10 ms on every run, even ones that never use a profile.
    // Load errors print on first profile use, inside `get()`.
    let profiles = crate::tier2::LazyProfiles::new(args.opts.profile_dir.clone());
    let (files, collect_errors) = crate::timing::span("collect", || collect_files(&resolved.paths));
    // A collection error (e.g. nonexistent path) is a failure too.
    // (Profile warnings never fail the run.)
    let mut any_failed = !collect_errors.is_empty();
    let mut stderr_lines: Vec<String> = Vec::new();
    stderr_lines.extend(collect_errors);
    let opts = &args.opts;
    let render_opts = RenderOpts {
        depth: resolved.depth,
        sig_len: opts.sig_len,
        comment_len: opts.comment_len,
        max_tokens: opts.max_tokens,
        show_ids: opts.ids,
    };
    // Outline in parallel; `collect` preserves input order, so the
    // output stays deterministic.
    let outcomes: Vec<(String, FileOutcome)> = crate::timing::span("outline-all", || {
        files
            .par_iter()
            .map(|f| (f.clone(), process_file(f, opts, &profiles)))
            .collect()
    });
    let mut stdout_text = String::new();
    let mut outlined: Vec<&FileOutline> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    {
        let _render = crate::timing::Span::new("render");
        for (_path, outcome) in &outcomes {
        match outcome {
            FileOutcome::Outlined(o, note, lines) => {
                if let Some(n) = note {
                    if !notes.contains(n) {
                        notes.push(n.clone());
                    }
                }
                outlined.push(o);
                if opts.json {
                    let rendered = render_outline_text(o, &render_opts);
                    let note = rendered.reduced.map(|(from, to)| {
                        format!("reduced {from} -> {to} to fit {} tokens", opts.max_tokens.unwrap_or(0))
                    });
                    stdout_text.push_str(&render_outline_json(o, rendered.depth_used, render_opts.depth, note));
                    stdout_text.push('\n');
                } else if opts.tree {
                    // Tree mode is the ID-free reading view; --json
                    // wins over it (see the --tree help text).
                    let rendered = crate::tree::render_outline_tree(o, lines, &render_opts);
                    stdout_text.push_str(&rendered.text);
                } else {
                    let rendered = render_outline_text(o, &render_opts);
                    stdout_text.push_str(&rendered.text);
                }
            }
            FileOutcome::Skipped(notice) => {
                stderr_lines.push(notice.clone());
            }
            FileOutcome::Failed(reason) => {
                any_failed = true;
                stderr_lines.push(format!("ERROR {_path} {reason}"));
            }
        }
        }
    }
    for note in notes {
        stderr_lines.push(note);
    }
    if opts.stats && !outlined.is_empty() {
        for o in &outlined {
            stderr_lines.push(render_stats_line(&o.path, &o.stats));
        }
        stderr_lines.push(render_stats_total(&total_stats(&outlined)));
    }
    if !stdout_text.is_empty() {
        print_stdout(&stdout_text);
    }
    for line in stderr_lines {
        eprintln!("{line}");
    }
    if any_failed {
        ExitCode::from(1)
    } else {
        ExitCode::from(0)
    }
}

/// Run-total stats with the exact pooled median section length
/// (recomputed from the outlined trees, not the median-of-medians
/// approximation in `Stats::aggregate`).
fn total_stats(outlined: &[&FileOutline]) -> Stats {
    let per_file: Vec<Stats> = outlined.iter().map(|o| o.stats.clone()).collect();
    let mut agg = Stats::aggregate(&per_file);
    let mut lengths: Vec<usize> = Vec::new();
    for o in outlined {
        let mut flat: Vec<&crate::model::Section> = Vec::new();
        crate::model::flatten(&o.sections, &mut flat);
        lengths.extend(flat.iter().map(|s| s.line_count()));
    }
    lengths.sort_unstable();
    agg.median_section_len = if lengths.is_empty() {
        0.0
    } else if lengths.len() % 2 == 1 {
        lengths[lengths.len() / 2] as f64
    } else {
        let m = lengths.len() / 2;
        (lengths[m - 1] + lengths[m]) as f64 / 2.0
    };
    agg
}

// ---------------------------------------------------------------------
// `get` command.
// ---------------------------------------------------------------------

/// Split a `PATH#ID` argument on the LAST `#`. Returns
/// `(path, Some(id))` only when the suffix after the last `#` is a
/// non-empty run of digits; otherwise the whole argument is a path
/// (paths containing `#` still work).
fn split_path_id(arg: &str) -> (String, Option<String>) {
    match arg.rfind('#') {
        Some(idx) => {
            let (path, suffix) = arg.split_at(idx);
            let id_part = &suffix[1..];
            if !id_part.is_empty() && id_part.chars().all(|c| c.is_ascii_digit()) {
                (path.to_string(), Some(id_part.to_string()))
            } else {
                (arg.to_string(), None)
            }
        }
        None => (arg.to_string(), None),
    }
}

fn run_get(top_opts: &OutlineOpts, get_opts: GetOpts, path_arg: String, id_args: Vec<String>) -> ExitCode {
    // Profiles load lazily (P4); errors print on first use.
    let profiles = crate::tier2::LazyProfiles::new(top_opts.profile_dir.clone());
    // The path argument may itself carry an id (`file.rs#12`).
    let (main_path, first_id) = split_path_id(&path_arg);
    let mut raw_ids: Vec<String> = Vec::new();
    if let Some(id) = first_id {
        raw_ids.push(id);
    }
    for arg in &id_args {
        let (p, id) = split_path_id(arg);
        match id {
            Some(id) => {
                if p != main_path {
                    eprintln!(
                        "rrg: get takes a single file; '{arg}' names a different file than '{main_path}'"
                    );
                    return ExitCode::from(2);
                }
                raw_ids.push(id);
            }
            None => raw_ids.push(arg.clone()),
        }
    }
    if raw_ids.is_empty() {
        eprintln!("rrg: usage: rrg get [OPTIONS] <PATH> <ID>...");
        return ExitCode::from(2);
    }
    // Load + outline the file (full tree: ids come from the complete
    // tree, independent of depth).
    let (outline, lines) = match load_text_file(&main_path, top_opts.max_file_bytes) {
        Ok((bytes, text)) => {
            let (outline, note, lines) = outline_loaded(&main_path, &bytes, &text, top_opts, &profiles);
            if let Some(n) = note {
                eprintln!("{n}");
            }
            (outline, lines)
        }
        Err(LoadError::Skipped(notice)) => {
            eprintln!("{notice}");
            return ExitCode::from(1);
        }
        Err(LoadError::Failed(reason)) => {
            eprintln!("ERROR {main_path} {reason}");
            return ExitCode::from(1);
        }
    };
    if let Some(want) = &get_opts.hash {
        let want = want.strip_prefix('@').unwrap_or(want).to_lowercase();
        if want != outline.hash {
            eprintln!(
                "warning: hash mismatch for {main_path}: expected {want}, actual {}; ids may be stale",
                outline.hash
            );
        }
    }
    let total = outline.total_lines;
    let max_id = crate::model::max_id(&outline.sections);
    let mut any_failed = false;
    let mut out = String::new();
    for raw in &raw_ids {
        let id: usize = match raw.parse() {
            Ok(n) => n,
            Err(_) => {
                eprintln!("ERROR invalid id `{raw}`: ids are positive integers");
                any_failed = true;
                continue;
            }
        };
        match crate::model::find_by_id(&outline.sections, id) {
            None => {
                any_failed = true;
                if max_id == 0 {
                    eprintln!("ERROR id {id} not found; file has no sections");
                } else {
                    eprintln!("ERROR id {id} not found; valid ids: 1-{max_id}");
                }
            }
            Some(section) => {
                let range = if section.start_line == section.end_line {
                    format!("L{}", section.start_line)
                } else {
                    format!("L{}-{}", section.start_line, section.end_line)
                };
                out.push_str(&format!("--- {main_path}#{id} {range} ---\n"));
                let lo = section.start_line.saturating_sub(get_opts.context).max(1);
                let hi = (section.end_line + get_opts.context).min(total);
                if lo <= hi {
                    let width = hi.to_string().len();
                    for n in lo..=hi {
                        let line = lines.get(n - 1).map(|s| s.as_str()).unwrap_or("");
                        if get_opts.raw {
                            out.push_str(line);
                            out.push('\n');
                        } else {
                            out.push_str(&format!("{n:>width$} | {line}\n"));
                        }
                    }
                }
            }
        }
    }
    if !out.is_empty() {
        print_stdout(&out);
    }
    if any_failed {
        ExitCode::from(1)
    } else {
        ExitCode::from(0)
    }
}

// ---------------------------------------------------------------------
// `line` and `find` commands.
// ---------------------------------------------------------------------

/// Render the depth-1 outline of already-loaded file content for
/// `--showrest`, marking sections that contain any of `targets`
/// with ` *`. The outline is the same root outline the outline
/// command prints (header included); a tier-fallback note goes to
/// stderr, as in `run_get`.
fn showrest_outline(
    display: &str,
    bytes: &[u8],
    text: &str,
    top_opts: &OutlineOpts,
    profiles: &crate::tier2::LazyProfiles,
    targets: &HashSet<usize>,
) -> String {
    let (outline, note, _lines) = outline_loaded(display, bytes, text, top_opts, profiles);
    if let Some(n) = note {
        eprintln!("{n}");
    }
    let render_opts = RenderOpts {
        depth: 1,
        sig_len: top_opts.sig_len,
        comment_len: top_opts.comment_len,
        max_tokens: None,
        show_ids: top_opts.ids,
    };
    crate::output::render_outline_text_marked(&outline, &render_opts, targets)
}

fn run_line(top_opts: &OutlineOpts, opts: FocusOpts, spec: String, path: String) -> ExitCode {
    let targets = match crate::lines::parse_line_spec(&spec) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("ERROR invalid line spec `{spec}`: {e}");
            return ExitCode::from(1);
        }
    };
    let (cfg, warning) = crate::lines::load_config();
    if let Some(w) = warning {
        eprintln!("{w}");
    }
    let context = crate::lines::resolve_context(opts.context, cfg.line_context);
    let (bytes, text) = match load_text_file(&path, top_opts.max_file_bytes) {
        Ok(pair) => pair,
        Err(LoadError::Skipped(notice)) => {
            eprintln!("{notice}");
            return ExitCode::from(1);
        }
        Err(LoadError::Failed(reason)) => {
            eprintln!("ERROR {path} {reason}");
            return ExitCode::from(1);
        }
    };
    let lines = crate::rules::normalize_lines(&text);
    let total = lines.len();
    // Validate: a target past the end of the file is an error. A
    // range whose start is in range but whose end runs past the
    // end is clamped, with a warning — never silently.
    let mut any_failed = false;
    let mut target_set: HashSet<usize> = HashSet::new();
    for t in &targets {
        let (a, b) = t.bounds();
        if a > total {
            eprintln!("ERROR line {a} out of range; {path} has {total} lines");
            any_failed = true;
        } else if b > total {
            eprintln!(
                "rrg: warning: range {a}-{b} runs past the end of {path} ({total} lines); showing {a}-{total}"
            );
            for n in a..=total {
                target_set.insert(n);
            }
        } else {
            for n in a..=b {
                target_set.insert(n);
            }
        }
    }
    if target_set.is_empty() {
        return ExitCode::from(1);
    }
    let mut sorted: Vec<usize> = target_set.iter().copied().collect();
    sorted.sort_unstable();
    let mut out = String::new();
    for (lo, hi) in crate::lines::merge_windows(&sorted, context, total) {
        let in_window: Vec<usize> = sorted.iter().copied().filter(|n| *n >= lo && *n <= hi).collect();
        let label = crate::lines::label_for(&in_window);
        out.push_str(&crate::lines::render_block(&path, &label, &lines, lo, hi, &target_set));
    }
    if opts.showrest {
        let profiles = crate::tier2::LazyProfiles::new(top_opts.profile_dir.clone());
        out.push_str(&showrest_outline(&path, &bytes, &text, top_opts, &profiles, &target_set));
    }
    if !out.is_empty() {
        print_stdout(&out);
    }
    if any_failed {
        ExitCode::from(1)
    } else {
        ExitCode::from(0)
    }
}

fn run_find(
    top_opts: &OutlineOpts,
    opts: FocusOpts,
    fixed_strings: bool,
    pattern: String,
    path: String,
) -> ExitCode {
    enum Matcher {
        Regex(regex::Regex),
        Literal(String),
    }
    impl Matcher {
        fn is_match(&self, line: &str) -> bool {
            match self {
                Matcher::Regex(re) => re.is_match(line),
                Matcher::Literal(lit) => line.contains(lit.as_str()),
            }
        }
    }
    let matcher = if fixed_strings {
        Matcher::Literal(pattern.clone())
    } else {
        match regex::Regex::new(&pattern) {
            Ok(re) => Matcher::Regex(re),
            Err(e) => {
                eprintln!("ERROR invalid regex `{pattern}`: {e}");
                return ExitCode::from(2);
            }
        }
    };
    let (cfg, warning) = crate::lines::load_config();
    if let Some(w) = warning {
        eprintln!("{w}");
    }
    let context = crate::lines::resolve_context(opts.context, cfg.find_context);
    let (files, collect_errors) = collect_files(&[path.clone()]);
    let mut any_failed = !collect_errors.is_empty();
    let mut stderr_lines: Vec<String> = collect_errors;
    let profiles = crate::tier2::LazyProfiles::new(top_opts.profile_dir.clone());
    let mut any_match = false;
    let mut searched_any = false;
    let mut out = String::new();
    for file in &files {
        let (bytes, text) = match load_text_file(file, top_opts.max_file_bytes) {
            Ok(pair) => pair,
            Err(LoadError::Skipped(notice)) => {
                stderr_lines.push(notice);
                continue;
            }
            Err(LoadError::Failed(reason)) => {
                any_failed = true;
                stderr_lines.push(format!("ERROR {file} {reason}"));
                continue;
            }
        };
        searched_any = true;
        let lines = crate::rules::normalize_lines(&text);
        let total = lines.len();
        let matches: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| matcher.is_match(l))
            .map(|(i, _)| i + 1)
            .collect();
        if matches.is_empty() {
            continue;
        }
        any_match = true;
        let match_set: HashSet<usize> = matches.iter().copied().collect();
        for (lo, hi) in crate::lines::merge_windows(&matches, context, total) {
            let in_window: Vec<usize> =
                matches.iter().copied().filter(|n| *n >= lo && *n <= hi).collect();
            let label = crate::lines::label_for(&in_window);
            out.push_str(&crate::lines::render_block(file, &label, &lines, lo, hi, &match_set));
        }
        if opts.showrest {
            out.push_str(&showrest_outline(file, &bytes, &text, top_opts, &profiles, &match_set));
        }
    }
    if !out.is_empty() {
        print_stdout(&out);
    }
    for line in stderr_lines {
        eprintln!("{line}");
    }
    if !any_match {
        if searched_any {
            println!("rrg: no matches for '{pattern}' in {path}");
        }
        return ExitCode::from(1);
    }
    if any_failed {
        ExitCode::from(1)
    } else {
        ExitCode::from(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::verify_tree;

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

    #[test]
    fn path_hash_id_splitting() {
        assert_eq!(split_path_id("src/a.rs#12"), ("src/a.rs".to_string(), Some("12".to_string())));
        // Split on the LAST `#`: a path containing `#` still works.
        assert_eq!(
            split_path_id("src/a#b.rs#7"),
            ("src/a#b.rs".to_string(), Some("7".to_string()))
        );
        // Non-numeric suffix: the whole thing is a path.
        assert_eq!(split_path_id("src/a#b.rs"), ("src/a#b.rs".to_string(), None));
        assert_eq!(split_path_id("plain.rs"), ("plain.rs".to_string(), None));
        assert_eq!(split_path_id("a.rs#"), ("a.rs#".to_string(), None));
    }

    #[test]
    fn outline_loaded_assigns_stable_ids() {
        // Tier 1 (rust): `fn a` and `fn b` are sections; the struct
        // between them is the third. (`fn b() {}` alone would be a
        // single-line non-section, so it is written multi-line.)
        let text = "fn a() {\n    x();\n}\n\nstruct S {\n    f: i32,\n}\n\nfn b() {\n}\n";
        let opts = OutlineOpts {
            depth: None,
            max_tokens: None,
            sig_len: 100,
            comment_len: 80,
            json: false,
            tree: false,
            tier: TierOpt::Auto,
            profile_dir: None,
            lang: Some("rust".to_string()),
            stats: false,
            max_file_bytes: 2_000_000,
            max_section_lines: 150,
            merge_min: 4,
            standalone_comments: false,
            no_comments: false,
            ids: false,
        };
        let profiles =  &crate::tier2::LazyProfiles::preloaded(crate::tier2::embedded_profiles().clone());
        let (o1, _, _) = outline_loaded("a.rs", text.as_bytes(), text, &opts, profiles);
        let (o2, _, _) = outline_loaded("a.rs", text.as_bytes(), text, &opts, profiles);
        let ids1: Vec<usize> = {
            let mut f = Vec::new();
            crate::model::flatten(&o1.sections, &mut f);
            f.iter().map(|s| s.id).collect()
        };
        let ids2: Vec<usize> = {
            let mut f = Vec::new();
            crate::model::flatten(&o2.sections, &mut f);
            f.iter().map(|s| s.id).collect()
        };
        assert_eq!(ids1, ids2);
        assert_eq!(ids1, vec![1, 2, 3]);
        // Ranges are nested and inside the file; leaves partition.
        let lines = normalize_lines(text);
        assert!(verify_tree(&o1.sections, lines.len(), &lines).is_ok());
        // Hash is deterministic and independent of the path label.
        assert_eq!(o1.hash, o2.hash);
        assert_eq!(o1.hash.len(), 6);
    }

    fn outline_opts(tier: TierOpt, lang: &str) -> OutlineOpts {
        OutlineOpts {
            depth: None,
            max_tokens: None,
            sig_len: 100,
            comment_len: 80,
            json: false,
            tree: false,
            tier,
            profile_dir: None,
            lang: Some(lang.to_string()),
            stats: false,
            max_file_bytes: 2_000_000,
            max_section_lines: 150,
            merge_min: 4,
            standalone_comments: false,
            no_comments: false,
            ids: false,
        }
    }

    #[test]
    fn tier_profile_forces_profile_tier() {
        let text = "fn a() {\n    x();\n}\n";
        let (o, note, _) = outline_loaded(
            "a.rs",
            text.as_bytes(),
            text,
            &outline_opts(TierOpt::Profile, "rust"),
             &crate::tier2::LazyProfiles::preloaded(crate::tier2::embedded_profiles().clone()),
        );
        assert_eq!(o.tier, Tier::Profile);
        assert!(note.is_none());
    }

    #[test]
    fn tier_auto_precedence_grammar_then_profile_then_generic() {
        let profiles =  &crate::tier2::LazyProfiles::preloaded(crate::tier2::embedded_profiles().clone());
        let rust = "fn a() {\n    x();\n}\n";
        let (o, _, _) =
            outline_loaded("a.rs", rust.as_bytes(), rust, &outline_opts(TierOpt::Auto, "rust"), profiles);
        assert_eq!(o.tier, Tier::Treesitter);
        let perl = "sub greet {\n    print 1;\n}\n";
        let (o, _, _) =
            outline_loaded("a.pl", perl.as_bytes(), perl, &outline_opts(TierOpt::Auto, "perl"), profiles);
        assert_eq!(o.tier, Tier::Profile);
        let txt = "hello world\n";
        let (o, _, _) =
            outline_loaded("a.zzz", txt.as_bytes(), txt, &outline_opts(TierOpt::Auto, "klingon"), profiles);
        assert_eq!(o.tier, Tier::Generic);
    }

    #[test]
    fn tier_profile_without_profile_falls_back_to_generic_with_note() {
        let text = "{\"a\": 1}\n";
        let (o, note, _) = outline_loaded(
            "a.json",
            text.as_bytes(),
            text,
            &outline_opts(TierOpt::Profile, "json"),
             &crate::tier2::LazyProfiles::preloaded(crate::tier2::embedded_profiles().clone()),
        );
        assert_eq!(o.tier, Tier::Generic);
        assert!(note.unwrap().contains("no profile"));
    }

    #[test]
    fn tier1_health_check_fallback_routes_to_profile() {
        // Mostly-broken Rust: the error share is above the 0.25
        // threshold, so tier 1 falls back — and the Rust profile
        // picks the file up instead of generic.
        let text = "fn broken( {\n    this is not rust {{\n    nor is this }}\n    {{{ garbage\n    }}} more garbage\n    fn also broken( {\n}\n";
        let (o, _, _) = outline_loaded(
            "a.rs",
            text.as_bytes(),
            text,
            &outline_opts(TierOpt::Auto, "rust"),
             &crate::tier2::LazyProfiles::preloaded(crate::tier2::embedded_profiles().clone()),
        );
        assert_eq!(o.tier, Tier::Profile);
    }
}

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

use std::collections::HashMap;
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

use crate::detect::{detect_with_content, from_name, Detected, LangKind};
use crate::model::{FileOutline, Section, Stats, Tier};
use crate::output::{
    render_comments_text, render_outline_json, render_outline_text_with_source, render_stats_line,
    render_stats_total, RenderOpts,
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

/// Options shared by the outline command. The outline-shaping
/// flags and `--tree` are `global`, so they also work after a
/// subcommand (`rrg line 3 file --show-comments`); `--json`,
/// `--stats`, and `--max-tokens` stay top-level-only because the
/// subcommands ignore them.
#[derive(Debug, Args)]
pub struct OutlineOpts {
    /// Maximum outline depth (default 1; 0 = file header only).
    #[arg(short, long, value_name = "N", global = true)]
    pub depth: Option<usize>,

    /// Auto-reduce depth so the outline fits within N tokens.
    #[arg(long, value_name = "N")]
    pub max_tokens: Option<usize>,

    /// Maximum signature/description length.
    #[arg(long, value_name = "N", default_value_t = 100, global = true)]
    pub sig_len: usize,

    /// Maximum attached-comment length.
    #[arg(long, value_name = "N", default_value_t = 80, global = true)]
    pub comment_len: usize,

    /// Emit JSON instead of the text outline.
    #[arg(long)]
    pub json: bool,

    /// Render the outline as an ID-free tree instead of the numbered
    /// format. Tree mode is the reading view. Ignored when --json is
    /// set (JSON wins). With `line`, the requested lines are inlined
    /// as detail lines under their section.
    #[arg(long, global = true)]
    pub tree: bool,

    /// Show comments as their own sections instead of attaching
    /// them to the following declaration. With the flag on, a
    /// comment is either a section or an annotation, never both:
    /// doc comments become `comment` sections and items lose their
    /// trailing `// ...` notes. Only has an effect together with
    /// `--show-comments` — with comments dropped (the default)
    /// there is nothing to make standalone. Applies to the
    /// tree-sitter and profile tiers; the generic fallback keeps
    /// its leading-comment annotation (see ASSUMPTIONS.md).
    #[arg(long, global = true)]
    pub standalone_comments: bool,

    /// Show comments in the outline. By default comments are
    /// dropped entirely: no trailing `// ...` annotation on items,
    /// and no `comment` sections for unattached comment blocks, so
    /// the outline shows code structure only, like codecore's, and
    /// the two can be compared head-to-head on structure alone.
    /// Comment lines are treated as blank for gap purposes (they do
    /// not become gap leaves). Applies to the tree-sitter, profile
    /// and generic tiers (the generic tier's leading-comment
    /// annotation is dropped too; a leaf made only of comments
    /// still shows, since its description *is* the comment text).
    #[arg(long, global = true)]
    pub show_comments: bool,

    /// Which extraction tier to use.
    #[arg(long, value_enum, default_value_t = TierOpt::Auto, global = true)]
    pub tier: TierOpt,

    /// Directory of extra TOML profiles (overrides embedded and
    /// `~/.config/rrg/profiles/` profiles by id).
    #[arg(long, value_name = "DIR", global = true)]
    pub profile_dir: Option<std::path::PathBuf>,

    /// Force a language (e.g. `rust`, `python`) instead of detecting it.
    #[arg(long, value_name = "NAME", global = true)]
    pub lang: Option<String>,

    /// Append the comment outline as a separate `comments:`
    /// section after the structural outline: Module B section
    /// candidates (first-sentence titles), nested by gev's
    /// combined rule (physical depth, indent, numbered labels),
    /// at the same `-d` depth as the structural outline.
    /// Markdown files use their heading outline for the comment
    /// section; languages with no comment profile get an empty
    /// comment section and a stderr notice. No comment
    /// percentages or counts are printed; unassociated code is
    /// never shown. The structural outline is unchanged when
    /// the flag is off.
    #[arg(long)]
    pub comments: bool,

    /// Print per-file statistics to stderr.
    #[arg(long)]
    pub stats: bool,

    /// Skip files larger than N bytes (default 2000000 = 2 MB).
    #[arg(long, value_name = "N", default_value_t = crate::model::defaults::MAX_FILE_BYTES, global = true)]
    pub max_file_bytes: usize,

    /// Split leaf sections longer than N lines (default 150).
    #[arg(long, value_name = "N", default_value_t = 150, global = true)]
    pub max_section_lines: usize,

    /// Merge runs of at least N consecutive one-line same-kind sections (default 4).
    #[arg(long, value_name = "N", default_value_t = 4, global = true)]
    pub merge_min: usize,
}

/// Pipeline-only outline options, extracted from [`OutlineOpts`]
/// for the published library entry points ([`outline_text`] /
/// [`outline_file`]). The CLI keeps its clap struct and converts
/// (see the `From` impl below). Render-only flags (`depth`,
/// `max_tokens`, `sig_len`, `comment_len`, `json`, `tree`,
/// `stats`) are deliberately absent: they never reach the
/// pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineOptions {
    /// Force a language instead of detecting it (`--lang`).
    pub lang: Option<String>,
    /// Which extraction tier to use (`--tier`).
    pub tier: TierOpt,
    /// Split leaf sections longer than this many lines
    /// (`--max-section-lines`).
    pub max_section_lines: usize,
    /// Merge runs of at least this many consecutive one-line
    /// same-kind sections (`--merge-min`).
    pub merge_min: usize,
    /// Show comments in the outline (`--show-comments`; see
    /// [`OutlineOpts`] for the full semantics).
    pub show_comments: bool,
    /// Show comments as their own sections
    /// (`--standalone-comments`).
    pub standalone_comments: bool,
    /// Skip files larger than this many bytes
    /// (`--max-file-bytes`; read only by the file-level entry
    /// point).
    pub max_file_bytes: usize,
}

impl Default for OutlineOptions {
    /// The CLI's current defaults.
    fn default() -> Self {
        OutlineOptions {
            lang: None,
            tier: TierOpt::Auto,
            max_section_lines: crate::model::defaults::MAX_LEAF_LINES,
            merge_min: crate::model::defaults::MERGE_RUN_MIN,
            show_comments: false,
            standalone_comments: false,
            max_file_bytes: crate::model::defaults::MAX_FILE_BYTES,
        }
    }
}

impl From<&OutlineOpts> for OutlineOptions {
    fn from(o: &OutlineOpts) -> Self {
        OutlineOptions {
            lang: o.lang.clone(),
            tier: o.tier,
            max_section_lines: o.max_section_lines,
            merge_min: o.merge_min,
            show_comments: o.show_comments,
            standalone_comments: o.standalone_comments,
            max_file_bytes: o.max_file_bytes,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Outline the file with a line or range shown inline as code
    /// under its section, so the line is highlighted without
    /// leaving the outline view.
    Line {
        /// Line spec: a number, a range `A-B`, or comma-separated
        /// items (`3,10-12`).
        spec: String,
        /// File to read lines from.
        path: String,
    },
    /// Search a file or directory for a regex, showing the matching
    /// lines.
    Find {
        /// Match the pattern literally instead of as a regex.
        #[arg(long, short = 'F')]
        fixed_strings: bool,
        /// Lines of context to show around each matching line, marked
        /// `|` (matches are `>`). Default 0: only the matching lines.
        #[arg(long, short = 'c', default_value_t = 0)]
        context: usize,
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

/// Dispatch: outline (default), `line`, or `find`.
pub fn run(args: Cli) -> ExitCode {
    match args.command {
        Some(Command::Line { spec, path }) => run_line(&args.opts, args.opts.tree, spec, path),
        Some(Command::Find { fixed_strings, context, pattern, path }) => {
            run_find(&args.opts, args.opts.tree, fixed_strings, context, pattern, path)
        }
        None => run_outline(args),
    }
}

// ---------------------------------------------------------------------
// File loading.
// ---------------------------------------------------------------------

/// What happened when a single file was processed: the result
/// of the published entry points ([`outline_text`] /
/// [`outline_file`]). Payloads are pre-formatted strings in the
/// CLI's voice (notices, reasons); a typed error enum is a
/// possible future version, not this one.
#[derive(Debug)]
pub enum OutlineOutcome {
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
    opts: &OutlineOptions,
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
        show_comments: opts.show_comments,
    };
    let t1opts = crate::tier1::Tier1Options {
        lang: detected.lang.clone(),
        max_section_lines: opts.max_section_lines,
        merge_run_min: opts.merge_min,
        standalone_comments: opts.standalone_comments,
        show_comments: opts.show_comments,
        ..crate::tier1::Tier1Options::default()
    };
    let t2opts = crate::tier2::Tier2Options {
        lang: detected.lang.clone(),
        max_section_lines: opts.max_section_lines,
        merge_run_min: opts.merge_min,
        standalone_comments: opts.standalone_comments,
        show_comments: opts.show_comments,
    };
    // The profile for this file is resolved lazily (P4): looking
    // it up loads the whole profile set (~10 ms), so it happens
    // only inside `try_profile`, never for a run that stays on
    // tier 1 or generic.
    let has_grammar = crate::tier1::has_grammar(&detected.lang);
    let use_treesitter = matches!(opts.tier, TierOpt::Auto | TierOpt::Treesitter) && has_grammar;
    let started = Instant::now();

    // Generic tier, panic-isolated. The `reason` is the machine-
    // readable fallback reason for JSON (Check 3); `None` when
    // generic is the intended tier, not a fallback.
    let generic = |note: Option<String>, reason: Option<&'static str>| -> (Vec<Section>, usize, usize, Tier, usize, Option<String>, Option<String>) {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| outline_generic(text, &t3opts))) {
            Ok(o) => (o.sections, o.splits, o.merges, Tier::Generic, 0, note, reason.map(|r| r.to_string())),
            Err(_) => (Vec::new(), 0, 0, Tier::Generic, 0, note, reason.map(|r| r.to_string())),
        }
    };
    // Profile tier, panic-isolated. `None` when there is no profile
    // or the tier panicked (the caller then falls back to generic).
    // Resolving the profile here is what loads the profile set
    // (see `LazyProfiles`): a tier-1 success never reaches this.
    let try_profile = |note: Option<String>, reason: Option<&'static str>| -> Option<(Vec<Section>, usize, usize, Tier, usize, Option<String>, Option<String>)> {
        let p = profiles
            .get()
            .for_lang(&detected.lang)
            .or_else(|| profiles.get().for_path(display))?;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::tier2::outline_profile(text, &p, &t2opts)
        })) {
            Ok(t2) => Some((t2.sections, t2.splits, t2.merges, t2.tier, 0, note, reason.map(|r| r.to_string()))),
            Err(_) => None,
        }
    };

    let (sections, splits, merges, tier, error_lines, note, fallback_reason) = crate::timing::span("tier", || if use_treesitter {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::tier1::outline_treesitter(text, &t1opts)
        })) {
            Ok(o) if !o.fallback => (o.sections, o.splits, o.merges, o.tier, o.error_region_lines, None, None),
            Ok(o) => {
                // Tier-1 health-check fallback: prefer tier 2 when
                // a profile exists for this language. The fallback
                // reason is tier 1's, whichever tier wins.
                let reason = o.fallback_reason.map(|r| r.to_string());
                match try_profile(None, None) {
                    Some(t2) if t2.3 == Tier::Profile => (t2.0, t2.1, t2.2, t2.3, t2.4, t2.5, reason),
                    _ => (o.sections, o.splits, o.merges, o.tier, o.error_region_lines, None, reason),
                }
            }
            Err(_) => generic(None, Some("tier-panic")),
        }
    } else if opts.tier == TierOpt::Generic {
        generic(None, None)
    } else if let Some(t2) = try_profile(if opts.tier == TierOpt::Treesitter {
        Some(format!(
            "rrg: note: tier 'treesitter' has no grammar for '{}'; falling back to profile",
            detected.lang
        ))
    } else {
        None
    }, if opts.tier == TierOpt::Treesitter { Some("no-grammar") } else { None }) {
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
        let reason = match opts.tier {
            TierOpt::Profile => Some("no-profile"),
            TierOpt::Treesitter => Some("no-grammar"),
            _ => None,
        };
        generic(note, reason)
    });
    let parse_ms = started.elapsed().as_secs_f64() * 1000.0;
    let stats = crate::timing::span("stats", || {
        Stats::compute(&sections, &lines, splits, merges, tier, error_lines, parse_ms)
    });
    // Unknown language (Check 3): the detection already knows
    // (`LangKind::Unknown`), but nothing surfaced it. Record it
    // on the outline for JSON consumers, and note it on stderr
    // when the user explicitly asked for the language.
    let lang_unknown = detected.kind == LangKind::Unknown;
    let lang_note = if lang_unknown && opts.lang.is_some() {
        Some(format!(
            "rrg: note: language '{}' is not recognized",
            detected.lang
        ))
    } else {
        None
    };
    (
        FileOutline {
            path: display.to_string(),
            lang: detected.lang,
            total_lines: lines.len(),
            tier,
            hash: fnv1a_hex(bytes),
            sections,
            stats,
            fallback_reason,
            lang_unknown,
        },
        note.or(lang_note),
        lines,
    )
}

/// Outline already-loaded file content: the published
/// in-memory entry point, wrapping the internal pipeline in the
/// same outer panic net as [`outline_file`] (a panic anywhere in
/// detection, normalization, a tier or stats computation is
/// reported as [`OutlineOutcome::Failed`] instead of aborting
/// the caller; the tier calls are individually isolated too).
/// `display` is both the outline's path label and the key for
/// profile-by-path matching.
///
/// The profile policy is the caller's explicit choice: the
/// entry points use exactly the profile set they are handed.
/// `LazyProfiles::new(dir)` layers the embedded profiles,
/// `~/.config/rrg/profiles/` and `dir` (later sources override
/// by id); `LazyProfiles::preloaded(ProfileSet::load_embedded())`
/// is embedded-only. The CLI passes the layered `new(...)` set.
///
/// Two environment behaviours are inherited, not configurable
/// per call: with `RRG_TIMING` set, timing spans print to
/// stderr (the flag is read once, process-wide); and a caught
/// panic still prints through the default panic hook — the
/// library installs no hook, so hosts that want silence must
/// install their own. Note also that
/// `FileOutline.stats.parse_time_ms` varies run to run, so
/// outlines are not byte-stable; compare structure, not stats,
/// for equality.
pub fn outline_text(
    display: &str,
    bytes: &[u8],
    text: &str,
    opts: &OutlineOptions,
    profiles: &crate::tier2::LazyProfiles,
) -> OutlineOutcome {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        outline_loaded(display, bytes, text, opts, profiles)
    })) {
        Ok((outline, note, lines)) => OutlineOutcome::Outlined(outline, note, lines),
        Err(_) => OutlineOutcome::Failed(
            "internal error while outlining (isolated; other files continue)".to_string(),
        ),
    }
}

/// Process one file end to end (load + outline): the published
/// file-level entry point. Loads the file itself (size limit
/// and binary check from `opts.max_file_bytes`, memory-mapped
/// read above 64 KiB, lossy UTF-8 decoding), then outlines it
/// via [`outline_text`], inheriting its panic isolation and the
/// profile-policy and environment notes documented there.
pub fn outline_file(
    path: &str,
    opts: &OutlineOptions,
    profiles: &crate::tier2::LazyProfiles,
) -> OutlineOutcome {
    match crate::timing::span("load", || load_text_file(path, opts.max_file_bytes)) {
        Ok((bytes, text)) => outline_text(path, &bytes, &text, opts, profiles),
        Err(LoadError::Skipped(notice)) => OutlineOutcome::Skipped(notice),
        Err(LoadError::Failed(reason)) => OutlineOutcome::Failed(reason),
    }
}

// ---------------------------------------------------------------------
// Comment outline (`--comments`).
// ---------------------------------------------------------------------

/// Build the appended comment section for one outlined file:
/// Module B section candidates nested by the combined rule
/// (`crate::extract::nest`) over the file's structural outline.
/// Markdown files use their heading outline instead (Module B has
/// no Markdown profile). Returns the comment sections plus an
/// optional stderr notice for languages with no comment profile.
/// Unassociated code is never shown: the section prints comments
/// only. The caller joins the normalized source lines to rebuild
/// the content (as gev does) — the extractor normalizes with the
/// same splitter, so the line coordinates match.
fn comment_sections(outline: &FileOutline, lines: &[String]) -> (Vec<Section>, Option<String>) {
    if outline.lang == "markdown" {
        return (markdown_comment_sections(&outline.sections), None);
    }
    let content = lines.join("\n");
    let input = crate::extract::SourceInput::new(&content)
        .with_language(&outline.lang)
        .with_path(std::path::Path::new(&outline.path));
    let extraction = crate::extract::extract_comments(input);
    if !extraction.supported {
        return (
            Vec::new(),
            Some(format!(
                "comments: no comment profile for {} — not supported yet",
                outline.lang
            )),
        );
    }
    (crate::extract::nest(&extraction, &outline.sections), None)
}

/// Comment sections for a Markdown file: the structural outline's
/// heading sections, re-kindled as `comment` sections (Module B
/// has no Markdown profile; the Markdown engine is the heading
/// outline). Non-heading children (intro prose leaves) are dropped,
/// so the section shows headings only, nested as the outline nests
/// them.
fn markdown_comment_sections(sections: &[Section]) -> Vec<Section> {
    sections
        .iter()
        .filter(|s| s.kind == "heading")
        .map(|s| {
            let mut c = Section::new("comment", &s.description, s.start_line, s.end_line);
            c.children = markdown_comment_sections(&s.children);
            c
        })
        .collect()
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
    let popts = OutlineOptions::from(opts);
    let render_opts = RenderOpts {
        depth: resolved.depth,
        sig_len: opts.sig_len,
        comment_len: opts.comment_len,
        max_tokens: opts.max_tokens,
        show_comments: opts.show_comments,
    };
    // Outline in parallel; `collect` preserves input order, so the
    // output stays deterministic.
    let outcomes: Vec<(String, OutlineOutcome)> = crate::timing::span("outline-all", || {
        files
            .par_iter()
            .map(|f| (f.clone(), outline_file(f, &popts, &profiles)))
            .collect()
    });
    let mut stdout_text = String::new();
    let mut outlined: Vec<&FileOutline> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    {
        let _render = crate::timing::Span::new("render");
        for (_path, outcome) in &outcomes {
        match outcome {
            OutlineOutcome::Outlined(o, note, lines) => {
                if let Some(n) = note {
                    if !notes.contains(n) {
                        notes.push(n.clone());
                    }
                }
                outlined.push(o);
                // The appended comment section (`--comments`):
                // computed per file from the same normalized
                // lines, nested over this file's structural
                // outline. An unsupported-language notice joins
                // the deduped notes on stderr.
                let comment_sections = if opts.comments {
                    let (sections, notice) = comment_sections(o, lines);
                    if let Some(n) = notice {
                        if !notes.contains(&n) {
                            notes.push(n);
                        }
                    }
                    Some(sections)
                } else {
                    None
                };
                if opts.json {
                    let rendered = render_outline_text_with_source(o, &render_opts, Some(lines));
                    let note = rendered.reduced.map(|(from, to)| {
                        format!("reduced {from} -> {to} to fit {} tokens", opts.max_tokens.unwrap_or(0))
                    });
                    stdout_text.push_str(&render_outline_json(
                        o,
                        rendered.depth_used,
                        render_opts.depth,
                        note,
                        comment_sections.as_deref(),
                    ));
                    stdout_text.push('\n');
                } else if opts.tree {
                    // Tree mode is the ID-free reading view; --json
                    // wins over it (see the --tree help text).
                    let rendered = crate::tree::render_outline_tree(o, lines, &render_opts, None);
                    stdout_text.push_str(&rendered.text);
                    if let Some(sections) = &comment_sections {
                        stdout_text.push_str(&crate::tree::render_comments_tree(
                            sections,
                            rendered.depth_used,
                            opts.sig_len,
                        ));
                    }
                } else {
                    let rendered = render_outline_text_with_source(o, &render_opts, Some(lines));
                    stdout_text.push_str(&rendered.text);
                    if let Some(sections) = &comment_sections {
                        stdout_text.push_str(&render_comments_text(
                            sections,
                            rendered.depth_used,
                            opts.sig_len,
                            opts.comment_len,
                        ));
                    }
                }
            }
            OutlineOutcome::Skipped(notice) => {
                stderr_lines.push(notice.clone());
            }
            OutlineOutcome::Failed(reason) => {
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
fn run_line(top_opts: &OutlineOpts, tree: bool, spec: String, path: String) -> ExitCode {
    let targets = match crate::lines::parse_line_spec(&spec) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("ERROR invalid line spec `{spec}`: {e}");
            return ExitCode::from(1);
        }
    };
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
    // The lines to show inline: exactly the targets, merged into
    // consecutive runs so no line is shown twice. Every shown line
    // is a target, marked `>`.
    let mut show: Vec<(usize, bool)> = Vec::new();
    for (lo, hi) in crate::lines::merge_runs(&sorted, total) {
        for n in lo..=hi {
            show.push((n, target_set.contains(&n)));
        }
    }
    // The outline is the base view (depth from `-d`, default 1),
    // with the shown lines injected inline under their section.
    // A tier-fallback note goes to stderr, as in the outline path.
    let profiles = crate::tier2::LazyProfiles::new(top_opts.profile_dir.clone());
    let popts = OutlineOptions::from(top_opts);
    let (outline, note, _lines) = match outline_text(&path, &bytes, &text, &popts, &profiles) {
        OutlineOutcome::Outlined(o, n, l) => (o, n, l),
        OutlineOutcome::Failed(reason) => {
            eprintln!("ERROR {path} {reason}");
            return ExitCode::from(1);
        }
        OutlineOutcome::Skipped(notice) => {
            // Unreachable (the content is already loaded, so
            // there is nothing to skip); kept for exhaustiveness.
            eprintln!("{notice}");
            return ExitCode::from(1);
        }
    };
    if let Some(n) = note {
        eprintln!("{n}");
    }
    let depth = top_opts.depth.unwrap_or(1).max(1);
    let render_opts = RenderOpts {
        depth,
        sig_len: top_opts.sig_len,
        comment_len: top_opts.comment_len,
        max_tokens: None,
        show_comments: top_opts.show_comments,
    };
    let out = if tree {
        let (by_section, _) =
            crate::output::assign_inline_lines(&outline.sections, depth, &lines, &show);
        crate::tree::render_outline_tree(&outline, &lines, &render_opts, Some(&by_section)).text
    } else {
        crate::output::render_outline_text_with_lines(&outline, &render_opts, &lines, &show)
    };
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
    tree: bool,
    fixed_strings: bool,
    context: usize,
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
    let (files, collect_errors) = collect_files(&[path.clone()]);
    let mut any_failed = !collect_errors.is_empty();
    let mut stderr_lines: Vec<String> = collect_errors;
    let mut any_match = false;
    let mut searched_any = false;
    let mut out = String::new();
    // The outline is the base view (depth from `-d`, default 1),
    // with the matching lines injected inline under their section,
    // marked `>` — the same presentation as `line`, so a search
    // shows each hit in its structural context instead of as a
    // bare grep block. (rg already does the grep form.)
    let profiles = crate::tier2::LazyProfiles::new(top_opts.profile_dir.clone());
    let popts = OutlineOptions::from(top_opts);
    let depth = top_opts.depth.unwrap_or(1).max(1);
    let render_opts = RenderOpts {
        depth,
        sig_len: top_opts.sig_len,
        comment_len: top_opts.comment_len,
        max_tokens: None,
        show_comments: top_opts.show_comments,
    };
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
        let (outline, note, _lines) = match outline_text(file, &bytes, &text, &popts, &profiles) {
            OutlineOutcome::Outlined(o, n, l) => (o, n, l),
            OutlineOutcome::Failed(reason) => {
                any_failed = true;
                stderr_lines.push(format!("ERROR {file} {reason}"));
                continue;
            }
            OutlineOutcome::Skipped(notice) => {
                // Unreachable (the content is already loaded);
                // kept for exhaustiveness.
                stderr_lines.push(notice);
                continue;
            }
        };
        if let Some(n) = note {
            stderr_lines.push(n);
        }
        // The lines to show inline: each match, marked `>`, plus
        // `--context` lines either side, marked `|`. Windows
        // overlap freely — a line that is both a match and a
        // context line of a neighbour is a target.
        let total = lines.len();
        let mut shown: HashMap<usize, bool> = HashMap::new();
        for &m in &matches {
            let lo = m.saturating_sub(context).max(1);
            let hi = (m + context).min(total);
            for n in lo..=hi {
                shown.entry(n).or_insert(false);
            }
            shown.insert(m, true);
        }
        let mut show: Vec<(usize, bool)> = shown.into_iter().collect();
        show.sort_unstable();
        if tree {
            let (by_section, _) =
                crate::output::assign_inline_lines(&outline.sections, depth, &lines, &show);
            out.push_str(
                &crate::tree::render_outline_tree(&outline, &lines, &render_opts, Some(&by_section))
                    .text,
            );
        } else {
            out.push_str(&crate::output::render_outline_text_with_lines(
                &outline,
                &render_opts,
                &lines,
                &show,
            ));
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
    fn outline_loaded_is_deterministic() {
        // Tier 1 (rust): `fn a` and `fn b` are sections; the struct
        // between them is the third. (`fn b() {}` alone would be a
        // single-line non-section, so it is written multi-line.)
        let text = "fn a() {\n    x();\n}\n\nstruct S {\n    f: i32,\n}\n\nfn b() {\n}\n";
        let opts = OutlineOptions {
            lang: Some("rust".to_string()),
            tier: TierOpt::Auto,
            max_section_lines: 150,
            merge_min: 4,
            standalone_comments: false,
            show_comments: false,
            max_file_bytes: 2_000_000,
        };
        let profiles =  &crate::tier2::LazyProfiles::preloaded(crate::tier2::embedded_profiles().clone());
        let (o1, _, _) = outline_loaded("a.rs", text.as_bytes(), text, &opts, profiles);
        let (o2, _, _) = outline_loaded("a.rs", text.as_bytes(), text, &opts, profiles);
        // Same outline structure, same order, on repeat runs.
        let descs1: Vec<&str> = {
            let mut f = Vec::new();
            crate::model::flatten(&o1.sections, &mut f);
            f.iter().map(|s| s.description.as_str()).collect()
        };
        let descs2: Vec<&str> = {
            let mut f = Vec::new();
            crate::model::flatten(&o2.sections, &mut f);
            f.iter().map(|s| s.description.as_str()).collect()
        };
        assert_eq!(descs1, descs2);
        assert_eq!(descs1, vec!["fn a() {", "struct S {", "f: i32,", "fn b() {"]);
        // Ranges are nested and inside the file; leaves partition.
        let lines = normalize_lines(text);
        assert!(verify_tree(&o1.sections, lines.len(), &lines).is_ok());
        // Hash is deterministic and independent of the path label.
        assert_eq!(o1.hash, o2.hash);
        assert_eq!(o1.hash.len(), 6);
    }

    fn outline_opts(tier: TierOpt, lang: &str) -> OutlineOptions {
        OutlineOptions {
            lang: Some(lang.to_string()),
            tier,
            max_section_lines: 150,
            merge_min: 4,
            standalone_comments: false,
            show_comments: false,
            max_file_bytes: 2_000_000,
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
    fn tsx_routes_to_tsx_grammar_and_typescript_profile() {
        // `.tsx` is its own language id: auto tier uses the TSX
        // grammar, and the tier-2 fallback keying still finds the
        // typescript profile (via its extension list) when the
        // profile tier is forced.
        let profiles = &crate::tier2::LazyProfiles::preloaded(crate::tier2::embedded_profiles().clone());
        let text = "export function Card() {\n  return <p>hi</p>;\n}\n";
        let (o, _, _) =
            outline_loaded("a.tsx", text.as_bytes(), text, &outline_opts(TierOpt::Auto, "tsx"), profiles);
        assert_eq!(o.lang, "tsx");
        assert_eq!(o.tier, Tier::Treesitter);
        let (o, _, _) =
            outline_loaded("a.tsx", text.as_bytes(), text, &outline_opts(TierOpt::Profile, "tsx"), profiles);
        assert_eq!(o.tier, Tier::Profile);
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

    // ---- `--comments` ----

    fn comments_for(path: &str, text: &str, lang: &str) -> (Vec<Section>, Option<String>) {
        let profiles = crate::tier2::LazyProfiles::preloaded(crate::tier2::embedded_profiles().clone());
        let (o, _, lines) = outline_loaded(path, text.as_bytes(), text, &outline_opts(TierOpt::Auto, lang), &profiles);
        comment_sections(&o, &lines)
    }

    #[test]
    fn comments_numbered_labels_nest() {
        // The combined rule nests `1.1` under `1.` and closes
        // both at `2.`, whatever the raw indents say.
        let text = "# 1. Alpha\nx = 1\n# 1.1 Beta\ny = 2\n# 2. Gamma\nz = 3\n";
        let (sections, notice) = comments_for("a.py", text, "python");
        assert!(notice.is_none());
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].description, "1. Alpha");
        assert_eq!(sections[0].kind, "comment");
        assert_eq!(sections[0].children.len(), 1);
        assert_eq!(sections[0].children[0].description, "1.1 Beta");
        assert_eq!(sections[1].description, "2. Gamma");
        assert!(sections[1].children.is_empty());
    }

    #[test]
    fn comments_unsupported_language_notice_and_empty_section() {
        let (sections, notice) = comments_for("a.json", "{\"a\": 1}\n", "json");
        assert!(sections.is_empty());
        let notice = notice.expect("unsupported notice");
        assert!(notice.contains("json"), "{notice}");
        assert!(notice.contains("not supported yet"), "{notice}");
    }

    #[test]
    fn comments_markdown_uses_headings_not_module_b() {
        // Markdown routes to the heading outline: no notice, and
        // the comment sections are the headings (kind `comment`),
        // nested as the outline nests them; prose leaves are gone.
        let text = "# Title\n\nintro text\n\n## Sub one\n\nbody one\n\n## Sub two\n\nbody two\n";
        let (sections, notice) = comments_for("a.md", text, "markdown");
        assert!(notice.is_none());
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].description, "Title");
        assert_eq!(sections[0].kind, "comment");
        let subs: Vec<&str> = sections[0]
            .children
            .iter()
            .map(|s| s.description.as_str())
            .collect();
        assert_eq!(subs, ["Sub one", "Sub two"]);
        assert!(sections[0].children.iter().all(|s| s.kind == "comment"));
    }

    #[test]
    fn comments_python_docstring_is_not_a_candidate() {
        // A module docstring is a string literal, not a comment:
        // it produces no candidate; only real `#` comments do.
        let text = "\"\"\"Module docs.\n\nMore docs.\n\"\"\"\n# Real section\nx = 1\n";
        let (sections, notice) = comments_for("a.py", text, "python");
        assert!(notice.is_none());
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].description, "Real section");
    }
}

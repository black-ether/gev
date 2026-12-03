//! Tier 2: data-driven TOML profiles.
//!
//! Languages without a tree-sitter grammar (or where the grammar will
//! not build) get a profile: comment syntax, string delimiters,
//! block style, and declaration regexes. Profiles live in
//! `profiles/*.toml`, are embedded in the binary at build time
//! (see `build.rs`), and can be overridden/extended from
//! `--profile-dir` and `~/.config/rrg/profiles/`.
//!
//! The matcher is lexer-aware: bracket matching skips strings and
//! comments, indentation matching respects continuation lines, and
//! end-keyword matching skips strings/comments the same way.
//! Sections then go through the shared rules in `rules.rs`
//! (partition guarantee, oversized splitting, tiny-run merging,
//! comment attachment).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use regex::Regex;
use serde::Deserialize;

use crate::model::{Section, Tier};
use crate::rules::{
    comment_block_sentence, indent_of, is_blank, looks_like_license, normalize_lines,
    normalize_ws, postprocess, strip_comment,
};

// ---------------------------------------------------------------------
// Profile format.
// ---------------------------------------------------------------------

/// Block style: how a declaration's body is delimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BlockStyle {
    /// `{` ... `}` (or the profile's `block_open`/`block_close`).
    Braces,
    /// Indentation (Python, Makefile, Dockerfile).
    Indent,
    /// `end` / `fi` / `done` keywords (Ruby, shell, Julia).
    EndKeyword,
    /// `<tag>` ... `</tag>` (markup).
    Tags,
    /// Headings: a section runs until the next heading of equal or
    /// higher level (Markdown).
    Headings,
}

/// One string delimiter: how a string literal opens and closes.
#[derive(Debug, Clone, Deserialize)]
pub struct StringSpec {
    /// Opening delimiter (literal text, e.g. `"`, `"""`, `` ` ``).
    pub open: String,
    /// Closing delimiter (literal text).
    pub close: String,
    /// Escape character inside the string, e.g. `\`. `None` means
    /// no escapes (raw strings, backticks).
    #[serde(default)]
    pub escape: Option<String>,
    /// The string may span lines (triple-quoted strings, backticks).
    #[serde(default)]
    pub multiline: bool,
    /// A prefix character immediately before the opener makes the
    /// string raw (no escapes), e.g. `r` for `r"..."` / `r"""..."""`.
    #[serde(default)]
    pub raw_prefix: Option<String>,
    /// Rust-style raw strings: `r#*"..."*#` — hashes between the
    /// raw prefix and the quote are part of the delimiter.
    #[serde(default)]
    pub hash_raw: bool,
    /// C++-style raw strings: `R"delim(...)delim"` — the delimiter
    /// between the quote and `(` is part of the closer.
    #[serde(default)]
    pub delim_raw: bool,
    /// Template literal: `${ ... }` regions inside are code, not
    /// string content (braces inside them count).
    #[serde(default)]
    pub template: bool,
}

/// A capture group reference: by index or by `(?P<name>...)` name.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum NameGroup {
    Index(usize),
    Name(String),
}

/// One declaration pattern.
#[derive(Debug, Clone, Deserialize)]
pub struct DeclSpec {
    /// Kind label for the section, e.g. `fn`, `class`, `target`.
    pub kind: String,
    /// Regex applied to the lexed (strings/comments blanked) line.
    /// Must be anchored (`^`) in practice; the first matching
    /// declaration in file order wins for a line.
    pub pattern: String,
    /// Capture group holding the declaration's name (for validation
    /// and reserved-word filtering; the rendered description is the
    /// source line itself).
    #[serde(default)]
    pub name_group: Option<NameGroup>,
    /// Capture group holding the heading level (headings style):
    /// the level is the captured text's character count, so a group
    /// capturing `###` is level 3.
    #[serde(default)]
    pub level_group: Option<NameGroup>,
    /// The section runs to the next declaration of the same kind
    /// (or EOF) instead of closing on a bracket/keyword — e.g. a
    /// Perl `package` or a Clojure `ns` form.
    #[serde(default)]
    pub eof_scope: bool,
}

/// A parsed TOML profile (raw form, before regex compilation).
#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    /// Language id this profile is for, e.g. `perl`.
    pub id: String,
    /// Display name (optional).
    #[serde(default)]
    pub language: Option<String>,
    /// File extensions (without dot).
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Exact filenames (e.g. `Makefile`, `Dockerfile`).
    #[serde(default)]
    pub filenames: Vec<String>,
    /// Shebang interpreters (e.g. `perl`).
    #[serde(default)]
    pub shebangs: Vec<String>,
    /// Line-comment marker, e.g. `//`, `#`, `;`.
    #[serde(default)]
    pub line_comment: Option<String>,
    /// Block-comment opener, e.g. `/*`.
    #[serde(default)]
    pub block_comment_open: Option<String>,
    /// Block-comment closer, e.g. `*/`.
    #[serde(default)]
    pub block_comment_close: Option<String>,
    /// Doc-comment prefixes (informational; doc comments are line
    /// comments for attachment purposes).
    #[serde(default)]
    pub doc_comment_prefixes: Vec<String>,
    /// Lines starting with one of these prefixes directly above a
    /// declaration belong to it (decorators `@`, attributes `#[`,
    /// C++ `template<...>` lines).
    #[serde(default)]
    pub decorator_prefixes: Vec<String>,
    /// String delimiters for lexing.
    #[serde(default, alias = "string")]
    pub strings: Vec<StringSpec>,
    /// How declaration bodies are delimited.
    pub block_style: BlockStyle,
    /// Opening bracket character for `braces` style (default `{`).
    /// Clojure uses `(`.
    #[serde(default)]
    pub block_open: Option<String>,
    /// Closing bracket character for `braces` style (default `}`).
    #[serde(default)]
    pub block_close: Option<String>,
    /// Keywords that close a block (end-keyword style).
    #[serde(default)]
    pub end_keywords: Vec<String>,
    /// Keywords that open a block needing an end keyword.
    #[serde(default)]
    pub block_open_keywords: Vec<String>,
    /// When true, a block-open keyword counts anywhere in a line;
    /// when false (default) it counts only as the line's first word
    /// or as `do` — so Ruby modifier `if` (`return if x`) does not
    /// open a block.
    #[serde(default)]
    pub block_open_anywhere: bool,
    /// Captured names in this list are not declarations (so a C
    /// function pattern does not claim `if (...) {`, and a JS
    /// method pattern does not claim `for (...) {`).
    #[serde(default)]
    pub reserved_words: Vec<String>,
    /// Block comments nest (`/* /* */ */`, Rust/Kotlin).
    #[serde(default)]
    pub nested_block_comments: bool,
    /// `<<EOF` heredocs: lines until the marker are string content.
    #[serde(default)]
    pub heredoc: bool,
    /// Declaration patterns, tried in order.
    #[serde(default, alias = "declaration")]
    pub declarations: Vec<DeclSpec>,
}

/// One compiled declaration: spec + regex.
#[derive(Debug, Clone)]
pub struct CompiledDecl {
    pub spec: DeclSpec,
    pub regex: Regex,
}

/// A profile with its declaration regexes compiled.
#[derive(Debug, Clone)]
pub struct CompiledProfile {
    pub profile: Profile,
    pub decls: Vec<CompiledDecl>,
    /// String specs sorted by opener length (longest first) so
    /// `"""` is tried before `"`.
    pub strings_by_len: Vec<StringSpec>,
}

fn group_value<'a>(caps: &'a regex::Captures, group: &NameGroup) -> Option<&'a str> {
    match group {
        NameGroup::Index(i) => caps.get(*i).map(|m| m.as_str()),
        NameGroup::Name(n) => caps.name(n).map(|m| m.as_str()),
    }
}

fn validate_group(regex: &Regex, group: &NameGroup, what: &str) -> Result<(), String> {
    match group {
        NameGroup::Index(i) => {
            if *i > regex.captures_len() - 1 {
                return Err(format!("{what} group index {i} out of range"));
            }
        }
        NameGroup::Name(n) => {
            if !regex.capture_names().any(|c| c == Some(n.as_str())) {
                return Err(format!("{what} group '{n}' does not exist"));
            }
        }
    }
    Ok(())
}

impl CompiledProfile {
    /// Parse TOML text and compile the declaration regexes.
    /// Any problem (bad TOML, bad regex, unknown block style, bad
    /// group reference, bad bracket) is an `Err` string — callers
    /// report and skip the profile, never panic.
    pub fn compile(toml_text: &str) -> Result<CompiledProfile, String> {
        let profile: Profile =
            toml::from_str(toml_text).map_err(|e| format!("invalid TOML: {e}"))?;
        if profile.id.trim().is_empty() {
            return Err("profile id is empty".to_string());
        }
        if profile.declarations.is_empty() {
            return Err(format!("profile '{}' declares no patterns", profile.id));
        }
        for (key, val) in [("block_open", &profile.block_open), ("block_close", &profile.block_close)] {
            if let Some(s) = val {
                if s.chars().count() != 1 {
                    return Err(format!("{key} must be a single character, got '{s}'"));
                }
            }
        }
        for spec in &profile.strings {
            if spec.open.is_empty() || spec.close.is_empty() {
                return Err(format!("profile '{}': empty string delimiter", profile.id));
            }
            if let Some(e) = &spec.escape {
                if e.chars().count() != 1 {
                    return Err(format!("profile '{}': escape must be one character", profile.id));
                }
            }
            if let Some(p) = &spec.raw_prefix {
                if p.chars().count() != 1 {
                    return Err(format!("profile '{}': raw_prefix must be one character", profile.id));
                }
            }
        }
        let mut decls = Vec::with_capacity(profile.declarations.len());
        for spec in &profile.declarations {
            let regex = Regex::new(&spec.pattern)
                .map_err(|e| format!("profile '{}': bad regex for kind '{}': {e}", profile.id, spec.kind))?;
            if let Some(g) = &spec.name_group {
                validate_group(&regex, g, "name").map_err(|e| {
                    format!("profile '{}' kind '{}': {e}", profile.id, spec.kind)
                })?;
            }
            if let Some(g) = &spec.level_group {
                validate_group(&regex, g, "level").map_err(|e| {
                    format!("profile '{}' kind '{}': {e}", profile.id, spec.kind)
                })?;
            }
            decls.push(CompiledDecl { spec: spec.clone(), regex });
        }
        let mut strings_by_len = profile.strings.clone();
        strings_by_len.sort_by_key(|s| std::cmp::Reverse(s.open.len()));
        Ok(CompiledProfile { profile, decls, strings_by_len })
    }

    pub fn block_open_char(&self) -> char {
        self.profile.block_open.as_deref().and_then(|s| s.chars().next()).unwrap_or('{')
    }

    pub fn block_close_char(&self) -> char {
        self.profile.block_close.as_deref().and_then(|s| s.chars().next()).unwrap_or('}')
    }

    /// Name captured by a declaration match (if it declares one).
    pub fn decl_name(&self, decl: &CompiledDecl, caps: &regex::Captures) -> Option<String> {
        decl.spec
            .name_group
            .as_ref()
            .and_then(|g| group_value(caps, g))
            .map(|s| s.to_string())
    }
}

// ---------------------------------------------------------------------
// Profile loading: embedded + user dir + --profile-dir.
// ---------------------------------------------------------------------

include!(concat!(env!("OUT_DIR"), "/embedded_profiles.rs"));

/// A set of profiles: embedded, plus any loaded from disk.
/// Later sources override earlier ones by profile id.
#[derive(Debug, Default)]
pub struct ProfileSet {
    by_id: HashMap<String, Arc<CompiledProfile>>,
    /// Problems found while loading (malformed profiles, skipped).
    pub errors: Vec<String>,
}

impl ProfileSet {
    pub fn empty() -> Self {
        Self::default()
    }

    /// Profile ids in the set, sorted.
    pub fn ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self.by_id.keys().map(|s| s.as_str()).collect();
        ids.sort_unstable();
        ids
    }

    pub fn has_profile(&self, lang: &str) -> bool {
        self.by_id.contains_key(lang)
    }

    pub fn for_lang(&self, lang: &str) -> Option<Arc<CompiledProfile>> {
        self.by_id.get(lang).cloned()
    }

    /// Find a profile by path: exact filename, then extension.
    pub fn for_path(&self, path: &str) -> Option<Arc<CompiledProfile>> {
        let file_name = path.rsplit('/').next().unwrap_or(path);
        let lower = file_name.to_lowercase();
        for p in self.by_id.values() {
            if p.profile.filenames.iter().any(|f| f.to_lowercase() == lower) {
                return Some(Arc::clone(p));
            }
        }
        if let Some(ext) = file_name.rsplit('.').next() {
            if ext != file_name {
                let ext = ext.to_lowercase();
                for p in self.by_id.values() {
                    if p.profile.extensions.iter().any(|e| e.to_lowercase() == ext) {
                        return Some(Arc::clone(p));
                    }
                }
            }
        }
        None
    }

    /// Load every `*.toml` file in `dir` (sorted), compiling each.
    /// Malformed profiles are recorded in `errors` and skipped;
    /// a missing directory is silently ignored.
    pub fn load_dir(&mut self, dir: &Path) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().map(|e| e == "toml").unwrap_or(false))
            .collect();
        files.sort();
        for path in files {
            let label = path.display().to_string();
            match std::fs::read_to_string(&path) {
                Err(e) => self.errors.push(format!("rrg: warning: cannot read profile '{label}': {e}")),
                Ok(text) => match CompiledProfile::compile(&text) {
                    Err(e) => self.errors.push(format!("rrg: warning: skipping malformed profile '{label}': {e}")),
                    Ok(compiled) => {
                        self.by_id.insert(compiled.profile.id.clone(), Arc::new(compiled));
                    }
                },
            }
        }
    }

    /// Load the embedded profiles (compiled once per process).
    pub fn load_embedded() -> ProfileSet {
        let mut set = ProfileSet::empty();
        for (id, text) in EMBEDDED_PROFILE_SOURCES {
            match CompiledProfile::compile(text) {
                Err(e) => set.errors.push(format!(
                    "rrg: warning: skipping malformed embedded profile '{id}': {e}"
                )),
                Ok(compiled) => {
                    set.by_id.insert(compiled.profile.id.clone(), Arc::new(compiled));
                }
            }
        }
        set
    }
}

impl Clone for ProfileSet {
    fn clone(&self) -> Self {
        ProfileSet { by_id: self.by_id.clone(), errors: self.errors.clone() }
    }
}

/// The embedded profile set, parsed once.
pub fn embedded_profiles() -> &'static ProfileSet {
    static ONCE: OnceLock<ProfileSet> = OnceLock::new();
    ONCE.get_or_init(ProfileSet::load_embedded)
}

/// User profile directory: `~/.config/rrg/profiles/`.
pub fn user_profile_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config").join("rrg").join("profiles"))
}

/// Load all profiles in precedence order (later overrides earlier
/// by id): embedded, then the user directory, then `--profile-dir`.
pub fn load_all_profiles(profile_dir: Option<&Path>) -> ProfileSet {
    let mut set = embedded_profiles().clone();
    if let Some(dir) = user_profile_dir() {
        set.load_dir(&dir);
    }
    if let Some(dir) = profile_dir {
        set.load_dir(dir);
    }
    set
}

/// Lazily-loaded profile set (P4 hotspot fix).
///
/// Eagerly loading profiles costs ~10 ms per run (parsing 18
/// embedded TOML profiles and compiling every declaration regex),
/// paid even by runs that never touch a profile — a cold start of
/// ~22 ms was nearly half profile loading. `LazyProfiles` defers
/// that work until a profile is actually consulted (the profile
/// tier, or a tier-1 health-check fallback). Detection does not
/// force the load for grammar languages (`detect::detected`
/// short-circuits on `has_grammar`), so a plain tree-sitter run
/// never pays it.
///
/// Observable change (deliberate, P4): malformed-profile notices
/// now print on first profile use instead of at startup — runs
/// that never need a profile stay silent about profiles they
/// never read. Runs that do use profiles see the same notices.
pub struct LazyProfiles {
    dir: Option<std::path::PathBuf>,
    once: OnceLock<ProfileSet>,
}

impl LazyProfiles {
    /// Load on first use from the standard sources, with
    /// `--profile-dir` `dir` taking precedence.
    pub fn new(dir: Option<std::path::PathBuf>) -> Self {
        LazyProfiles { dir, once: OnceLock::new() }
    }

    /// Pre-loaded set (tests): `get()` returns it without loading.
    pub fn preloaded(set: ProfileSet) -> Self {
        let lazy = LazyProfiles::new(None);
        let _ = lazy.once.set(set);
        lazy
    }

    /// The profile set, loading it on first call. Load errors
    /// (malformed profiles) print to stderr once, at that point.
    pub fn get(&self) -> &ProfileSet {
        self.once.get_or_init(|| {
            let set = load_all_profiles(self.dir.as_deref());
            for e in &set.errors {
                eprintln!("{e}");
            }
            set
        })
    }
}

// ---------------------------------------------------------------------
// Lexer: blank strings/comments out of each line (preserving byte
// positions) so bracket/keyword matching never sees code inside a
// string or comment. Delimiters themselves are kept; only the
// content between them becomes spaces.
// ---------------------------------------------------------------------

/// One lexed line.
#[derive(Debug, Clone)]
struct LexedLine {
    /// Original line with string/comment content replaced by spaces.
    clean: String,
    /// True when the line starts a new logical line (not a
    /// continuation of the previous one: not inside brackets, a
    /// multi-line string/comment/heredoc, or after a trailing
    /// operator/comma/backslash).
    logical_start: bool,
    /// True when the line may start a declaration: not inside a
    /// multi-line string/comment/heredoc and not a continuation
    /// after a trailing operator/comma/backslash. Unlike
    /// `logical_start`, lines inside a block's brackets still
    /// qualify — a method inside a class body is a declaration,
    /// not a continuation of the class line.
    decl_start: bool,
    /// True when the line holds no code at all (only a string,
    /// comment, or whitespace) — never a declaration start.
    comment_only: bool,
    /// True when the line starts inside a multi-line string (or is
    /// a heredoc content line): gap filling uses it to derive
    /// string spans, so runs inside one string merge into a single
    /// leaf instead of one per paragraph.
    in_string: bool,
    /// Visual indent width (spaces count 1, tabs advance to a
    /// multiple of 4).
    indent: usize,
}

#[derive(Debug)]
struct Lexed {
    lines: Vec<LexedLine>,
    /// 1-based inclusive spans of block comments.
    block_spans: Vec<(usize, usize)>,
}

/// Lexer frames; an empty stack is normal code.
enum Frame {
    BlockComment { depth: usize, start_line: usize },
    Str { close: String, escape: Option<char>, template: bool, multiline: bool },
    /// Inside `${ ... }` of a template string; `depth` counts `{`.
    Interp { depth: usize },
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Try to parse a heredoc opener at `line[j..]` (which starts with
/// `<<`). Returns the marker when this is a heredoc: the marker
/// starts with an uppercase letter, or the opener uses `-`/`~`, or
/// the marker is quoted. That keeps Ruby's `arr << item` (lowercase
/// append) from being mistaken for a heredoc.
fn heredoc_marker(line: &[u8], j: usize) -> Option<String> {
    let mut k = j + 2;
    let mut dashed = false;
    if k < line.len() && (line[k] == b'-' || line[k] == b'~') {
        dashed = true;
        k += 1;
    }
    let mut quoted = false;
    let mut quote = 0u8;
    if k < line.len() && (line[k] == b'\'' || line[k] == b'"') {
        quoted = true;
        quote = line[k];
        k += 1;
    }
    let start = k;
    if k >= line.len() || !(line[k].is_ascii_alphabetic() || line[k] == b'_') {
        return None;
    }
    while k < line.len() && is_ident_char(line[k]) {
        k += 1;
    }
    let marker = std::str::from_utf8(&line[start..k]).ok()?.to_string();
    if quoted {
        if k < line.len() && line[k] == quote {
            return Some(marker);
        }
        return None;
    }
    if dashed || marker.chars().next().map(|c| c.is_ascii_uppercase()).unwrap_or(false) {
        Some(marker)
    } else {
        None
    }
}

/// True when a (right-trimmed) cleaned line continues onto the next
/// line: it ends with a comma, backslash, operator, or the
/// two-character operators `->` / `=>`. Deliberately narrow: `/`,
/// `=`, `%`, `*` and `.` also end lines that do NOT continue
/// (`COPY ... ./`, `ENV FOO=`, `COPY *.txt /app/`, `COPY . .`),
/// and a bare `>` or `<` ends generics and tags
/// (`template <typename T>`, `<div>`), so none of those count.
fn line_continues(trimmed_end: &str) -> bool {
    if trimmed_end.ends_with("->") || trimmed_end.ends_with("=>") {
        return true;
    }
    trimmed_end
        .chars()
        .last()
        .map(|c| matches!(c, ',' | '\\' | '+' | '-' | '&' | '|' | '^'))
        .unwrap_or(false)
}

fn lex_source(source_lines: &[String], profile: &CompiledProfile) -> Lexed {
    let p = &profile.profile;
    let line_marker = p.line_comment.as_deref();
    let block_open = p.block_comment_open.as_deref();
    let block_close = p.block_comment_close.as_deref();
    let n = source_lines.len();
    let mut out: Vec<LexedLine> = Vec::with_capacity(n);
    let mut block_spans: Vec<(usize, usize)> = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    let mut heredoc: Option<String> = None;
    let mut heredoc_queue: Vec<String> = Vec::new();
    // Stack state at each line's start (for logical-line starts).
    let mut multiline_at_start: Vec<bool> = Vec::with_capacity(n);

    for (i, raw_line) in source_lines.iter().enumerate() {
        multiline_at_start.push(!stack.is_empty() || heredoc.is_some() || !heredoc_queue.is_empty());
        // A line starts inside a multi-line string when a
        // multi-line string frame is open above it (a non-multiline
        // string frame is popped at the previous line end, so it
        // can never span lines; block comments and heredocs are
        // tracked separately and do not count).
        let starts_in_string = stack
            .iter()
            .any(|f| matches!(f, Frame::Str { multiline: true, .. }));
        let bytes = raw_line.as_bytes();
        let mut clean: Vec<u8> = bytes.to_vec();

        // Heredoc content line: the whole line is string, until a
        // line whose trimmed text is exactly the marker.
        if heredoc.is_none() && !heredoc_queue.is_empty() && stack.is_empty() {
            heredoc = Some(heredoc_queue.remove(0));
        }
        if let Some(marker) = &heredoc {
            for b in clean.iter_mut() {
                *b = b' ';
            }
            if raw_line.trim() == marker {
                heredoc = None;
            }
            out.push(LexedLine {
                clean: String::from_utf8_lossy(&clean).into_owned(),
                logical_start: false, // filled in below
                decl_start: false, // filled in below
                comment_only: !raw_line.trim().is_empty(),
                in_string: true, // heredoc content is string content
                indent: indent_of(raw_line),
            });
            continue;
        }

        let mut j = 0usize;
        while j < bytes.len() {
            match stack.last_mut() {
                Some(Frame::BlockComment { depth, start_line }) => {
                    if let Some(close) = block_close {
                        if bytes[j..].starts_with(close.as_bytes()) {
                            for b in &mut clean[j..j + close.len()] {
                                *b = b' ';
                            }
                            j += close.len();
                            if *depth == 1 {
                                let s = *start_line;
                                block_spans.push((s, i + 1));
                                stack.pop();
                            } else {
                                *depth -= 1;
                            }
                            continue;
                        }
                    }
                    if p.nested_block_comments {
                        if let Some(open) = block_open {
                            if bytes[j..].starts_with(open.as_bytes()) {
                                for b in &mut clean[j..j + open.len()] {
                                    *b = b' ';
                                }
                                j += open.len();
                                *depth += 1;
                                continue;
                            }
                        }
                    }
                    clean[j] = b' ';
                    j += 1;
                }
                Some(Frame::Str { close, escape, template, .. }) => {
                    // Escape: skip the escaped char too.
                    if let Some(e) = *escape {
                        if bytes[j] == e as u8 && j + 1 < bytes.len() {
                            clean[j] = b' ';
                            clean[j + 1] = b' ';
                            j += 2;
                            continue;
                        }
                    }
                    // Template interpolation: `${` switches to code.
                    if *template && bytes[j..].starts_with(b"${") {
                        stack.push(Frame::Interp { depth: 1 });
                        j += 2;
                        continue;
                    }
                    if bytes[j..].starts_with(close.as_bytes()) {
                        // Delimiters stay in the cleaned line (they
                        // keep bracket balance for raw C++ strings).
                        j += close.len();
                        stack.pop();
                        continue;
                    }
                    clean[j] = b' ';
                    j += 1;
                }
                Some(Frame::Interp { depth }) => {
                    if let Some(m) = line_marker {
                        if bytes[j..].starts_with(m.as_bytes()) {
                            for b in &mut clean[j..] {
                                *b = b' ';
                            }
                            break;
                        }
                    }
                    if let Some(open) = block_open {
                        if bytes[j..].starts_with(open.as_bytes()) {
                            for b in &mut clean[j..j + open.len()] {
                                *b = b' ';
                            }
                            j += open.len();
                            stack.push(Frame::BlockComment { depth: 1, start_line: i + 1 });
                            continue;
                        }
                    }
                    // Nested strings inside the interpolation.
                    if let Some(spec) = try_open_string(bytes, j, profile) {
                        j += spec.0;
                        stack.push(spec.1);
                        continue;
                    }
                    if bytes[j] == b'{' {
                        *depth += 1;
                        j += 1;
                        continue;
                    }
                    if bytes[j] == b'}' {
                        *depth -= 1;
                        let done = *depth == 0;
                        j += 1;
                        if done {
                            stack.pop();
                        }
                        continue;
                    }
                    j += 1;
                }
                None => {
                    if let Some(m) = line_marker {
                        if bytes[j..].starts_with(m.as_bytes()) {
                            for b in &mut clean[j..] {
                                *b = b' ';
                            }
                            break;
                        }
                    }
                    if let Some(open) = block_open {
                        if bytes[j..].starts_with(open.as_bytes()) {
                            for b in &mut clean[j..j + open.len()] {
                                *b = b' ';
                            }
                            j += open.len();
                            stack.push(Frame::BlockComment { depth: 1, start_line: i + 1 });
                            continue;
                        }
                    }
                    if let Some(spec) = try_open_string(bytes, j, profile) {
                        j += spec.0;
                        stack.push(spec.1);
                        continue;
                    }
                    if p.heredoc && bytes[j..].starts_with(b"<<") {
                        if let Some(marker) = heredoc_marker(bytes, j) {
                            heredoc_queue.push(marker);
                        }
                        j += 2;
                        continue;
                    }
                    j += 1;
                }
            }
        }
        // An unterminated non-multiline string ends at end of line.
        if let Some(Frame::Str { multiline, .. }) = stack.last() {
            if !multiline {
                stack.pop();
            }
        }
        let clean_str = String::from_utf8_lossy(&clean).into_owned();
        let comment_only = !raw_line.trim().is_empty() && clean_str.trim().is_empty();
        out.push(LexedLine {
            clean: clean_str,
            logical_start: false, // filled in below
            decl_start: false, // filled in below
            comment_only,
            in_string: starts_in_string,
            indent: indent_of(raw_line),
        });
    }
    // Unclosed block comment runs to end of file.
    if let Some(Frame::BlockComment { start_line, .. }) = stack.last() {
        block_spans.push((*start_line, n));
    }

    // Logical-line starts: bracket depth + trailing continuations.
    // Declaration starts: only the trailing-operator rule (a line
    // inside a block's brackets can still declare, e.g. a method
    // inside a class body).
    let mut depth: i64 = 0;
    let mut continues_next = false;
    let mut trailing_prev = false;
    for (i, line) in out.iter_mut().enumerate() {
        let depth_before = depth;
        let mut delta: i64 = 0;
        for c in line.clean.chars() {
            match c {
                '(' | '[' | '{' => delta += 1,
                ')' | ']' | '}' => delta -= 1,
                _ => {}
            }
        }
        depth = (depth_before + delta).max(0);
        let trailing_cont = line_continues(line.clean.trim_end());
        line.logical_start =
            !multiline_at_start[i] && depth_before == 0 && !continues_next;
        line.decl_start = !multiline_at_start[i] && !trailing_prev;
        continues_next = trailing_cont || depth > 0;
        trailing_prev = trailing_cont;
    }
    Lexed { lines: out, block_spans }
}

/// Try to open a string at byte offset `j` of `line`. Returns
/// `(bytes consumed for the opener, frame to push)`. Handles plain,
/// raw-prefix (`r"..."`), Rust hash-raw (`r#"..."#`) and C++
/// delimiter-raw (`R"delim(...)delim"`) forms. The opener bytes stay
/// in the cleaned line; only the content is blanked.
fn try_open_string(
    line: &[u8],
    j: usize,
    profile: &CompiledProfile,
) -> Option<(usize, Frame)> {
    for spec in &profile.strings_by_len {
        if !line[j..].starts_with(spec.open.as_bytes()) {
            continue;
        }
        let open_len = spec.open.len();
        // Rust hash-raw: `r#*"..."*#` — count `#` before the quote.
        if spec.hash_raw {
            if let Some(prefix) = &spec.raw_prefix {
                let pc = prefix.as_bytes()[0];
                let mut k = j;
                let mut hashes = 0usize;
                while k > 0 && line[k - 1] == b'#' {
                    hashes += 1;
                    k -= 1;
                }
                if k > 0 && line[k - 1] == pc && (k < 2 || !is_ident_char(line[k - 2])) {
                    let close = format!("{}{}", spec.close, "#".repeat(hashes));
                    return Some((
                        open_len,
                        Frame::Str { close, escape: None, template: false, multiline: spec.multiline },
                    ));
                }
            }
        }
        // C++ delimiter-raw: `R"delim(` ... `)delim"`.
        if spec.delim_raw && j > 0 && line[j - 1] == b'R' && (j < 2 || !is_ident_char(line[j - 2])) {
            let mut k = j + open_len;
            let mut delim = String::new();
            while k < line.len() && line[k] != b'(' && delim.len() <= 16 {
                let c = line[k] as char;
                if c == ' ' || c == ')' || c == '\\' || c == '"' {
                    break;
                }
                delim.push(c);
                k += 1;
            }
            if k < line.len() && line[k] == b'(' {
                let close = format!("){}{}", delim, spec.close);
                return Some((
                    open_len,
                    Frame::Str { close, escape: None, template: false, multiline: true },
                ));
            }
        }
        // Plain raw prefix: `r"..."` (no escapes).
        if let Some(prefix) = &spec.raw_prefix {
            let pc = prefix.as_bytes()[0];
            if j > 0 && line[j - 1] == pc && (j < 2 || !is_ident_char(line[j - 2])) {
                return Some((
                    open_len,
                    Frame::Str {
                        close: spec.close.clone(),
                        escape: None,
                        template: false,
                        multiline: spec.multiline,
                    },
                ));
            }
        }
        return Some((
            open_len,
            Frame::Str {
                close: spec.close.clone(),
                escape: spec.escape.as_deref().and_then(|s| s.chars().next()),
                template: spec.template,
                multiline: spec.multiline,
            },
        ));
    }
    None
}

// ---------------------------------------------------------------------
// Matcher: declarations -> block ends -> nesting -> gap filling.
// ---------------------------------------------------------------------

/// Options for the profile tier.
#[derive(Debug, Clone)]
pub struct Tier2Options {
    /// Language id (drives comment markers in gap leaves).
    pub lang: String,
    /// Split leaf sections longer than this many lines.
    pub max_section_lines: usize,
    /// Merge runs of at least this many one-line same-kind sections.
    pub merge_run_min: usize,
    /// Show comments as their own sections instead of attaching
    /// them to the following declaration (`--standalone-comments`).
    pub standalone_comments: bool,
    /// Show comments in the outline (`--show-comments`). Off by
    /// default: no trailing annotation on items, and no `comment`
    /// sections for unattached comment blocks.
    pub show_comments: bool,
}

impl Default for Tier2Options {
    fn default() -> Self {
        Self {
            lang: "unknown".to_string(),
            max_section_lines: crate::model::defaults::MAX_LEAF_LINES,
            merge_run_min: crate::model::defaults::MERGE_RUN_MIN,
            standalone_comments: false,
            show_comments: false,
        }
    }
}

/// Outcome of a profile outline.
#[derive(Debug)]
pub struct Tier2Outcome {
    pub sections: Vec<Section>,
    pub splits: usize,
    pub merges: usize,
    /// `Profile` on success, `Generic` when the file fell back.
    pub tier: Tier,
    /// True when the generic tier produced these sections instead.
    pub fallback: bool,
    /// Why the file fell back (`None` on success).
    pub fallback_reason: Option<&'static str>,
}

/// A declaration match before block-end computation.
#[derive(Debug, Clone)]
struct RawDecl {
    /// 0-based declaration line.
    line: usize,
    kind: String,
    name: Option<String>,
    level: usize,
    eof_scope: bool,
    /// Byte offset where the regex match ended on the decl line
    /// (end-keyword scanning starts after it).
    match_end: usize,
    /// 0-based inclusive end line (filled in by `compute_end`).
    end: usize,
    /// 0-based first line of the section (decorators/comments).
    start: usize,
    comment: Option<String>,
}

fn find_decls(profile: &CompiledProfile, lexed: &Lexed) -> Vec<RawDecl> {
    let mut out = Vec::new();
    for (i, line) in lexed.lines.iter().enumerate() {
        if !line.decl_start || line.comment_only || line.clean.trim().is_empty() {
            continue;
        }
        for decl in &profile.decls {
            let Some(caps) = decl.regex.captures(&line.clean) else {
                continue;
            };
            let name = profile.decl_name(decl, &caps);
            if let Some(n) = &name {
                if profile.profile.reserved_words.iter().any(|w| w == n) {
                    continue;
                }
            }
            let level = decl
                .spec
                .level_group
                .as_ref()
                .and_then(|g| group_value(&caps, g))
                .map(|s| s.chars().count())
                .unwrap_or(0);
            out.push(RawDecl {
                line: i,
                kind: decl.spec.kind.clone(),
                name,
                level,
                eof_scope: decl.spec.eof_scope,
                match_end: caps.get(0).map(|m| m.end()).unwrap_or(0),
                end: i,
                start: i,
                comment: None,
            });
            break;
        }
    }
    out
}

/// PowerShell-only prototype: turn each parameter inside a `param(...)`
/// block into a proper `parameter` section (a child of the `param`
/// section), titled by its `[type]$Name` line, spanning its attribute
/// lines. A parameter is multi-line (attributes + type/name), so it
/// cannot be a profile pattern — tier2's declaration model is one
/// line per section, and a bare regex would also claim `$var = ...`
/// assignments outside any param block. This scans only inside a
/// `param` block's span, so it cannot misfire elsewhere. Runs after
/// `compute_end` (the param block's span must be known — this is why
/// the `brace_end` fix is a prerequisite: without it the param section
/// is cut short at the first `{` inside its paren group and the
/// parameters after it are not inside it) and before nesting. Gated
/// to the PowerShell profile id, so no other language is affected.
fn add_param_decls(
    decls: &mut Vec<RawDecl>,
    lexed: &Lexed,
    profile: &CompiledProfile,
) {
    if profile.profile.id != "powershell" {
        return;
    }
    let Ok(param_re) = regex::Regex::new(
        // A bracket group may nest one level (`[string[]]`,
        // `[object[]]` array types), so the group content is
        // non-bracket chars or a nested `[...]` group — a plain
        // `[^\]]*` stops at the first `]` inside `[string[]]` and
        // the parameter is missed entirely.
        r"^\s*(?:\[(?:[^\[\]]|\[[^\[\]]*\])*\]\s*)*\$(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*(?:=|,|\)|$)",
    ) else {
        return;
    };
    let param_spans: Vec<(usize, usize)> = decls
        .iter()
        .filter(|d| d.kind == "param")
        .map(|d| (d.line, d.end))
        .collect();
    if param_spans.is_empty() {
        return;
    }
    let mut new_decls: Vec<RawDecl> = Vec::new();
    // Decls to drop: control-flow declarations inside a parameter's
    // attribute lines (e.g. the `if`/`else` of a `[ValidateScript({
    // ... })]`) would overlap the parameter section as siblings and
    // fail `verify_tree`'s sibling-overlap check. They sit inside an
    // attribute value, not outline structure.
    let mut drop_lines: Vec<usize> = Vec::new();
    for (pstart, pend) in &param_spans {
        let mut li = pstart + 1;
        while li <= *pend {
            if lexed.lines[li].comment_only {
                li += 1;
                continue;
            }
            let Some(caps) = param_re.captures(&lexed.lines[li].clean) else {
                li += 1;
                continue;
            };
            let name = caps.name("name").map(|m| m.as_str().to_string());
            let decl_line = li;
            let start = param_attr_start(decl_line, *pstart, lexed, &param_re);
            // End via `blockless_end`, not `logical_end`: inside the
            // `param(...)` paren group (and inside function bodies)
            // `logical_start` is false for every line, so
            // `logical_end` runs to the end of the enclosing block
            // and the parameter would swallow the rest of the block
            // as children. `blockless_end` returns the decl line
            // (or the bracket-group close for a multi-line default).
            // One exception: a bracketless decl line (a typeless
            // `$Name,`) — `blockless_end` returns `logical_end` for
            // it, which is the enclosing block's end here, so a
            // typeless parameter must end at its own line.
            let has_bracket = lexed.lines[decl_line]
                .clean
                .chars()
                .any(|c| matches!(c, '(' | '[' | '{' | ')' | ']' | '}'));
            let mut param_decl = RawDecl {
                line: decl_line,
                kind: "parameter".to_string(),
                name,
                level: 0,
                eof_scope: false,
                match_end: caps.get(0).map(|m| m.end()).unwrap_or(0),
                end: decl_line,
                start,
                comment: None,
            };
            if has_bracket {
                param_decl.end = blockless_end(lexed, &param_decl);
            }
            let end = param_decl.end;
            for d in decls.iter() {
                if d.line >= start && d.line < decl_line {
                    drop_lines.push(d.line);
                }
            }
            new_decls.push(param_decl);
            li = end + 1;
        }
    }
    if !drop_lines.is_empty() {
        decls.retain(|d| !drop_lines.contains(&d.line));
    }
    decls.extend(new_decls);
    decls.sort_by_key(|d| d.line);
}

/// Extend a parameter declaration's start backward over its attribute
/// lines. Attribute lines start with `[`; a multi-line attribute
/// (e.g. `[ValidateScript({ ... })]`, `[ValidateSet(...)]`) spans
/// lines, so the scan tracks bracket depth going up: a closer seen
/// below means a group opened above, and the scan continues while
/// inside such a group. Stops at a blank line, at the previous
/// parameter's declaration line, or at a line that is neither an
/// attribute line nor inside a bracket group. Never goes above the
/// `param(` line.
fn param_attr_start(
    decl_line: usize,
    param_line: usize,
    lexed: &Lexed,
    param_re: &regex::Regex,
) -> usize {
    let mut start = decl_line;
    let mut need: i64 = 0;
    while start > param_line + 1 {
        let above = start - 1;
        let clean = lexed.lines[above].clean.trim();
        if clean.is_empty() {
            break;
        }
        if param_re.is_match(&lexed.lines[above].clean) {
            break;
        }
        let (openers, closers) = bracket_counts(&lexed.lines[above].clean);
        need = (need + closers).saturating_sub(openers);
        if clean.starts_with('[') || need > 0 {
            start = above;
        } else {
            break;
        }
    }
    start
}

/// Count bracket openers and closers on a clean line.
fn bracket_counts(clean: &str) -> (i64, i64) {
    let mut openers = 0i64;
    let mut closers = 0i64;
    for c in clean.chars() {
        match c {
            '(' | '[' | '{' => openers += 1,
            ')' | ']' | '}' => closers += 1,
            _ => {}
        }
    }
    (openers, closers)
}

/// Last non-blank line at or before `end` (0-based), or `None`.
fn last_non_blank(lines: &[String], end: usize) -> Option<usize> {
    (0..=end.min(lines.len().saturating_sub(1)))
        .rev()
        .find(|&i| !is_blank(&lines[i]))
}

/// Logical end of the declaration starting at `line`: the last
/// consecutive continuation line.
fn logical_end(lexed: &Lexed, line: usize) -> usize {
    let mut end = line;
    while end + 1 < lexed.lines.len() && !lexed.lines[end + 1].logical_start {
        end += 1;
    }
    end
}

/// Compute one declaration's end line (0-based inclusive).
fn compute_end(
    decl: &RawDecl,
    decls: &[RawDecl],
    lexed: &Lexed,
    lines: &[String],
    profile: &CompiledProfile,
) -> usize {
    let n = lines.len();
    let next_decl_line = decls
        .iter()
        .find(|d| d.line > decl.line)
        .map(|d| d.line)
        .unwrap_or(n);
    let end = match profile.profile.block_style {
        BlockStyle::Braces => brace_end(decl, next_decl_line, lexed, lines, profile),
        BlockStyle::Indent => indent_end(decl, lexed, profile),
        BlockStyle::EndKeyword => end_keyword_end(decl, decls, lexed, lines, profile),
        BlockStyle::Tags => tag_end(decl, lexed),
        BlockStyle::Headings => {
            let next = decls
                .iter()
                .find(|d| d.line > decl.line && d.level <= decl.level && d.level > 0)
                .map(|d| d.line)
                .unwrap_or(n);
            last_non_blank(lines, next.saturating_sub(1)).unwrap_or(decl.line)
        }
    };
    let end = if decl.eof_scope {
        let next_same = decls
            .iter()
            .find(|d| d.line > decl.line && d.kind == decl.kind)
            .map(|d| d.line)
            .unwrap_or(n);
        last_non_blank(lines, next_same.saturating_sub(1)).unwrap_or(decl.line)
    } else {
        end
    };
    end.min(n.saturating_sub(1))
}

/// End of a declaration with no block: the last line of its own
/// bracket group (the group the decl line opened, closed on the
/// line its net bracket change returns to zero), bounded above by
/// the logical end. The bound matters inside an enclosing block:
/// `logical_end` alone runs to the enclosing block's end, because
/// lines inside any open bracket group are not logical starts —
/// so a one-line `param(...)` inside a function body would span
/// the whole function. A group that opens and closes on the decl
/// line itself ends the section there. (Corner, documented not
/// handled: a declaration line ending in a trailing operator after
/// a balanced group — no such declaration exists in the profiles —
/// would lose its continuation lines.)
fn blockless_end(lexed: &Lexed, decl: &RawDecl) -> usize {
    let logical = logical_end(lexed, decl.line);
    let mut net: i64 = 0;
    let mut opened = false;
    for c in lexed.lines[decl.line].clean.chars() {
        match c {
            '(' | '[' | '{' => {
                net += 1;
                opened = true;
            }
            ')' | ']' | '}' => net -= 1,
            _ => {}
        }
    }
    if opened && net <= 0 {
        // The group opened and closed on the decl line itself.
        return logical.min(decl.line);
    }
    if !opened {
        return logical;
    }
    for li in decl.line + 1..lexed.lines.len() {
        for c in lexed.lines[li].clean.chars() {
            match c {
                '(' | '[' | '{' => net += 1,
                ')' | ']' | '}' => net -= 1,
                _ => {}
            }
        }
        if net <= 0 {
            return logical.min(li);
        }
    }
    logical
}

/// Braces style: the first opener at/after the decl line opens the
/// block; the block ends where the depth returns to zero. With no
/// opener before the next declaration, the section is just its
/// logical lines. An unclosed block runs to the last non-blank line.
///
/// The opener must appear within the declaration's own header: the
/// header is the decl line plus its continuation lines, i.e. while
/// the bracket group the decl line opened (`(`, `[`, `{`) is still
/// open. Once that group closes with no `{` seen, the declaration
/// has no block — it ends at its logical end instead of scanning on
/// for the next `{` in the file. Without this, PowerShell's
/// `param(...)` (a paren group, no braces) swallows everything up
/// to the first `{` of the next `if` block.
///
/// Closers before the block's first opener are noise from the
/// enclosing construct (the `}` that closes the previous sibling on
/// a `} else {` line) and never count. When the block's depth hits
/// zero mid-line and an opener follows on that same line
/// (`} else {`, `} catch {`), the block ends at the previous
/// non-blank line — the shared line belongs to the next construct,
/// matching codecore, whose brace parser makes it the next node's
/// header. When the depth hits zero with no opener after it on the
/// line, the block ends on that line.
fn brace_end(
    decl: &RawDecl,
    next_decl_line: usize,
    lexed: &Lexed,
    lines: &[String],
    profile: &CompiledProfile,
) -> usize {
    let open = profile.block_open_char();
    let close = profile.block_close_char();
    let mut depth: i64 = 0;
    let mut seen = false;
    // Net depth over all bracket kinds, for the header-close rule.
    let mut all_depth: i64 = 0;
    // True when the decl line itself left a bracket group open.
    let mut header_open = false;
    for li in decl.line..lexed.lines.len() {
        if li >= next_decl_line && !seen {
            break;
        }
        // Did the block's depth hit zero via a closer on this line,
        // and did an opener follow that zero on the same line?
        let mut zeroed = false;
        let mut opener_after_zero = false;
        for c in lexed.lines[li].clean.chars() {
            if c == open && (seen || all_depth <= 0) {
                // Before the block opens, a `{` nested inside a bracket
                // group the declaration opened (e.g. a `[ValidateScript({
                // ... })]` scriptblock inside PowerShell's `param(...)`)
                // is not this declaration's block opener — it belongs to
                // the nested group. Only a `{` at the declaration's own
                // bracket level opens its block. Once the block is open,
                // every `{` counts toward depth so the matching close is
                // found (a nested `if {` must not end the enclosing
                // function at its own `}`).
                depth += 1;
                seen = true;
                if zeroed {
                    opener_after_zero = true;
                }
            } else if c == close {
                if seen {
                    depth -= 1;
                    if depth == 0 {
                        zeroed = true;
                        opener_after_zero = false;
                    }
                    if depth < 0 {
                        depth = 0;
                    }
                }
            }
            match c {
                '(' | '[' | '{' => all_depth += 1,
                ')' | ']' | '}' => all_depth -= 1,
                _ => {}
            }
        }
        if li == decl.line {
            header_open = all_depth > 0;
        } else if !seen && header_open && all_depth <= 0 {
            // The header's own bracket group closed with no block
            // opener inside it: this declaration has no block.
            return blockless_end(lexed, decl);
        }
        if zeroed && !opener_after_zero {
            return li;
        }
        if zeroed && opener_after_zero {
            // Shared `} else {` line: the block ended before it.
            // (Defensive: never end before the decl line itself.)
            let end = last_non_blank(lines, li.saturating_sub(1)).unwrap_or(decl.line);
            return end.max(decl.line);
        }
        if all_depth < 0 {
            all_depth = 0;
        }
    }
    if !seen {
        return blockless_end(lexed, decl);
    }
    last_non_blank(lines, lines.len() - 1).unwrap_or(decl.line)
}

/// Indent style: the block runs until the first logical-start line
/// at or below the declaration's indent (blank lines, comment-only
/// lines and decorator lines neither end it nor extend it).
fn indent_end(decl: &RawDecl, lexed: &Lexed, profile: &CompiledProfile) -> usize {
    let decl_indent = lexed.lines[decl.line].indent;
    let mut end = logical_end(lexed, decl.line);
    for li in decl.line + 1..lexed.lines.len() {
        let line = &lexed.lines[li];
        if line.clean.trim().is_empty() {
            continue;
        }
        if line.comment_only {
            continue;
        }
        let trimmed = line.clean.trim_start();
        let is_decorator = profile
            .profile
            .decorator_prefixes
            .iter()
            .any(|d| trimmed.starts_with(d.as_str()));
        if is_decorator {
            continue;
        }
        if line.logical_start && line.indent <= decl_indent {
            break;
        }
        end = li;
    }
    end
}

/// End-keyword style: a keyword stack over word tokens. At most one
/// block-opener counts per line (so Ruby's `while x do` opens one
/// block, not two); every end keyword counts. Words after `.` or
/// `:` are method calls/symbols, not keywords. A declaration at or
/// below the decl's indent while only the decl's own block is open
/// ends an endless (keyword-less) declaration early. When the decl
/// line itself opens a brace, brace matching wins instead.
fn end_keyword_end(
    decl: &RawDecl,
    decls: &[RawDecl],
    lexed: &Lexed,
    lines: &[String],
    profile: &CompiledProfile,
) -> usize {
    // Brace on the decl line itself (or a K&R `{` alone on the next
    // line)? Then braces delimit it — a shell `run() {` body must
    // not be scanned for end keywords (`echo done` is not a `done`).
    let mut net: i64 = 0;
    for c in lexed.lines[decl.line].clean.chars() {
        if c == '{' {
            net += 1;
        } else if c == '}' {
            net -= 1;
        }
    }
    if net > 0 {
        return brace_end(decl, usize::MAX, lexed, lines, profile);
    }
    if decl.line + 1 < lexed.lines.len()
        && lexed.lines[decl.line + 1].logical_start
        && lexed.lines[decl.line + 1].clean.trim_start().starts_with('{')
    {
        return brace_end(decl, usize::MAX, lexed, lines, profile);
    }
    let p = &profile.profile;
    let decl_indent = lexed.lines[decl.line].indent;
    // "Blockless" declarations never open a block: an assignment-style
    // definition (`farewell(name) = ...`, Ruby's endless
    // `def foo = 42`), recognised by an `=` outside parentheses on
    // the declaration line (a default argument's `=` is inside
    // parens and does not count). Only for those may a following
    // declaration at or below this indent end the section early —
    // a nested declaration at the same indent (Julia `struct`
    // inside an unindented `module`) is inside this block, not a
    // sibling.
    let decl_line_text = &lexed.lines[decl.line].clean;
    let mut paren_depth: i64 = 0;
    let mut blockless = false;
    for c in decl_line_text.chars() {
        match c {
            '(' | '[' | '{' => paren_depth += 1,
            ')' | ']' | '}' => paren_depth -= 1,
            '=' if paren_depth <= 0 => {
                blockless = true;
                break;
            }
            _ => {}
        }
    }
    let mut depth: i64 = 1;
    for li in decl.line..lexed.lines.len() {
        let line = &lexed.lines[li];
        if li > decl.line {
            // Endless-declaration guard (see above).
            if blockless
                && depth == 1
                && line.logical_start
                && line.indent <= decl_indent
                && decls.iter().any(|d| d.line == li)
            {
                return last_non_blank(lines, li.saturating_sub(1)).unwrap_or(decl.line);
            }
        }
        let text = &line.clean;
        let bytes = text.as_bytes();
        // Word tokens with byte offsets.
        let mut k = 0usize;
        let mut first_word = true;
        let mut openers = 0i64;
        let mut enders = 0i64;
        let mut line_enders: Vec<()> = Vec::new();
        while k < bytes.len() {
            let b = bytes[k];
            if !(b.is_ascii_alphabetic() || b == b'_') {
                k += 1;
                continue;
            }
            let start = k;
            while k < bytes.len() && is_ident_char(bytes[k]) {
                k += 1;
            }
            let word = &text[start..k];
            // On the decl line, only tokens after the regex match.
            if li == decl.line && start < decl.match_end {
                first_word = false;
                continue;
            }
            // `.end` / `:end` are a method call / symbol, not a keyword.
            let preceded = if start == 0 { None } else { Some(bytes[start - 1] as char) };
            if matches!(preceded, Some('.') | Some(':')) {
                first_word = false;
                continue;
            }
            if p.end_keywords.iter().any(|w| w == word) {
                // An end keyword counts when it is the line's first
                // word, follows a `;`, or shares the line with a
                // block opener (`if x then y end`). A bare word
                // mid-line (`echo done`) is an argument, not a
                // closer. `openers` is computed below, so enders
                // are collected first and applied after the line
                // scan — see the `line_enders` handling.
                if first_word {
                    enders += 1;
                } else {
                    // Look back over spaces: `; end` counts.
                    let mut b = start;
                    while b > 0 && (bytes[b - 1] == b' ' || bytes[b - 1] == b'\t') {
                        b -= 1;
                    }
                    if b > 0 && bytes[b - 1] == b';' {
                        enders += 1;
                    } else {
                        line_enders.push(());
                    }
                }
            } else if p.block_open_keywords.iter().any(|w| w == word) {
                let counts = p.block_open_anywhere || first_word || word == "do";
                if counts && openers == 0 {
                    openers = 1;
                }
            }
            first_word = false;
        }
        // Mid-line end keywords on a line that opened a block
        // (`if x then y end`, `foo do ... end`) close that block.
        if openers > 0 {
            enders += line_enders.len() as i64;
        }
        depth += openers - enders;
        if depth <= 0 {
            return li;
        }
    }
    last_non_blank(lines, lines.len() - 1).unwrap_or(decl.line)
}

/// Tags style: the opening tag on the decl line opens the block;
/// the matching closing tag ends it. Self-closing tags do not open.
fn tag_end(decl: &RawDecl, lexed: &Lexed) -> usize {
    let Some(name) = decl.name.clone() else {
        return logical_end(lexed, decl.line);
    };
    let open_pat = format!("<{name}");
    let close_pat = format!("</{name}>");
    let mut depth: i64 = 0;
    let mut seen = false;
    for li in decl.line..lexed.lines.len() {
        let text = &lexed.lines[li].clean;
        let mut rest = text.as_str();
        while !rest.is_empty() {
            if let Some(pos) = rest.find(&open_pat) {
                let after = rest[pos + open_pat.len()..].chars().next();
                let is_open = matches!(after, Some(' ') | Some('>') | Some('/') | None);
                let self_closing = rest[pos..].split('>').next().map(|t| t.trim_end().ends_with('/')).unwrap_or(false);
                if is_open && !self_closing {
                    depth += 1;
                    seen = true;
                }
                rest = &rest[pos + open_pat.len()..];
                continue;
            }
            if let Some(pos) = rest.find(&close_pat) {
                depth -= 1;
                rest = &rest[pos + close_pat.len()..];
                continue;
            }
            break;
        }
        if seen && depth <= 0 {
            return li;
        }
    }
    logical_end(lexed, decl.line)
}

// ---------------------------------------------------------------------
// Comment attachment + tree building.
// ---------------------------------------------------------------------

/// Strip one line of a block comment (`/* ... */`, `<!-- ... -->`).
fn strip_block_comment_line(line: &str) -> String {
    let mut t = line.trim();
    for (open, close) in [("/*", "*/"), ("<!--", "-->")] {
        if let Some(rest) = t.strip_prefix(open) {
            t = rest;
        }
        if let Some(rest) = t.strip_suffix(close) {
            t = rest;
        }
    }
    let t = t.trim_start_matches(['*', ' ']).trim_end_matches(['*', ' ']);
    normalize_ws(t)
}

/// Attach a comment to a declaration: extend `start` upward over
/// decorator lines, then over an adjacent comment block. License
/// text never attaches. Returns the comment's first sentence.
fn attach_comment(
    decl: &mut RawDecl,
    lines: &[String],
    lexed: &Lexed,
    profile: &CompiledProfile,
    standalone: bool,
    show_comments: bool,
) {
    let p = &profile.profile;
    // Decorators / attributes directly above the declaration.
    while decl.start > 0 {
        let prev = lines[decl.start - 1].trim_start();
        if prev.is_empty() {
            break;
        }
        if p.decorator_prefixes.iter().any(|d| prev.starts_with(d.as_str())) {
            decl.start -= 1;
        } else {
            break;
        }
    }
    // Standalone comments (`--standalone-comments`): keep the
    // decorator extension above but skip the comment block, so it
    // stays uncovered and gap filling turns it into its own
    // `comment` section. Dropped comments (`--show-comments`) are
    // handled below instead: no text is stored, but the
    // declaration's range still extends to cover the comment block
    // as header lines, so the lines stay covered without a
    // `comment` section (see `rules::verify_tree`'s partition rule).
    if standalone {
        return;
    }
    // Adjacent comment block above the (possibly extended) start.
    let markers: Vec<&str> = p.line_comment.as_deref().into_iter().collect();
    let mut block: Vec<String> = Vec::new();
    let mut first = decl.start;
    let mut li = decl.start;
    while li > 0 {
        let idx = li - 1;
        let line = &lines[idx];
        if line.trim_start().starts_with("#!") {
            break;
        }
        let in_block = lexed.block_spans.iter().any(|&(s, e)| idx + 1 >= s && idx + 1 <= e);
        if in_block {
            block.push(strip_block_comment_line(line));
            first = idx;
            li = idx;
            continue;
        }
        match strip_comment(line, &markers) {
            Some(text) => {
                block.push(text);
                first = idx;
                li = idx;
            }
            None => break,
        }
    }
    if block.is_empty() {
        return;
    }
    block.reverse();
    let joined = normalize_ws(&block.join(" "));
    if !show_comments {
        // No text, but cover the block as header lines — even a
        // license block, which otherwise becomes a `header`
        // section of its own.
        decl.start = first;
        return;
    }
    if joined.is_empty() || looks_like_license(&joined) {
        return;
    }
    decl.comment = comment_block_sentence(&[joined]);
    decl.start = first;
}

/// Kind of a gap leaf from its lines: `header` for a top-of-file
/// license block, `comment` for all-comment runs (or a leading
/// triple-quoted docstring), else `code`. Every gap leaf is a
/// synthetic gap (`synthetic=true, gap=true`) — not just headers.
fn gap_kind(lines: &[String], start: usize, end: usize, lang: &str, top_of_file: bool, lexed: &Lexed) -> (String, bool, bool) {
    let first = lines[start - 1].trim();
    for (open, close) in [("/*", "*/"), ("<!--", "-->")] {
        if first.starts_with(open) {
            let mut texts: Vec<String> = Vec::new();
            let mut close_line: Option<usize> = None;
            for (off, line) in lines[start - 1..end].iter().enumerate() {
                let t = line.trim();
                let t = t.strip_prefix(open).unwrap_or(t);
                let (t, closed) = match t.find(close) {
                    Some(p) => (&t[..p], true),
                    None => (t, false),
                };
                let t = t.trim_start_matches(['*', ' ']).trim();
                if !t.is_empty() {
                    texts.push(t.to_string());
                }
                if closed {
                    close_line = Some(start + off);
                    break;
                }
            }
            if close_line == Some(end) {
                if top_of_file && looks_like_license(&texts.join(" ")) {
                    return ("header".to_string(), true, true);
                }
                return ("comment".to_string(), true, true);
            }
            break;
        }
    }
    let markers = crate::rules::line_comment_markers(lang);
    let mut all_comment = true;
    let mut texts: Vec<String> = Vec::new();
    for (off, line) in lines[start - 1..end].iter().enumerate() {
        if is_blank(line) {
            continue;
        }
        let n = start + off;
        let in_block = lexed.block_spans.iter().any(|&(s, e)| n >= s && n <= e);
        if in_block {
            texts.push(strip_block_comment_line(line));
            continue;
        }
        match strip_comment(line, markers) {
            Some(t) => texts.push(t),
            None => {
                all_comment = false;
            }
        }
    }
    let docstring_start = first.starts_with("\"\"\"") || first.starts_with("'''");
    if top_of_file && looks_like_license(&texts.join(" ")) && all_comment {
        return ("header".to_string(), true, true);
    }
    if all_comment || docstring_start {
        return ("comment".to_string(), true, true);
    }
    ("code".to_string(), true, true)
}

/// Multi-line string spans (1-based inclusive) derived from the
/// lexer's per-line `in_string` state: a maximal run of lines
/// starting inside a multi-line string, extended one line back to
/// the opener line (which starts outside the string). A single-line
/// string opens and closes on one line, so it never forms a span.
fn string_spans(lexed: &Lexed) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < lexed.lines.len() {
        if !lexed.lines[i].in_string {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < lexed.lines.len() && lexed.lines[j].in_string {
            j += 1;
        }
        // Run is lines i+1..=j (1-based); the opener is line i.
        spans.push((i, j));
        i = j;
    }
    spans
}

/// Gap leaves for an uncovered line span: maximal runs of
/// consecutive non-blank lines.
/// With standalone comments on, a run is split at comment/code
/// boundaries so comment-only lines form their own `comment`
/// leaves instead of being swallowed into a neighbouring `code`
/// leaf (e.g. a `#0.3| ...` comment line directly below a
/// hashtable and directly above its `if`, with no blank line
/// anywhere in the run).
///
/// Two run-level rules apply before that split, in both modes
/// (mirroring tier1's `gap_leaves`):
/// * a run starting inside a multi-line string span merges every
///   run inside that span into one leaf (a module docstring is
///   one leaf, not one per paragraph);
/// * a delimiter-only run (bare closers: `}`, `});`, `} else {`,
///   …) folds into the previous leaf in this gap as a trailer
///   line, or is held to fold into the next leaf as a header
///   line. When the whole gap is delimiter-only runs, no leaf is
///   produced here: the span is returned so the caller can fold it
///   into a neighbouring section (or keep one leaf when there is
///   no neighbour at all).
fn gap_leaves(
    lines: &[String],
    start: usize,
    end: usize,
    lang: &str,
    lexed: &Lexed,
    standalone: bool,
    show_comments: bool,
    profile: &CompiledProfile,
) -> (Vec<Section>, Option<(usize, usize)>) {
    let spans = string_spans(lexed);
    let mut out = Vec::new();
    let mut i = start;
    // A comment-only run held for the next code leaf (leading
    // comments before the first code line of the gap).
    let mut pending: Option<(usize, usize)> = None;
    // A leading delimiter-only run held for the next leaf.
    let mut pending_delim: Option<(usize, usize)> = None;
    while i <= end {
        while i <= end && is_blank(&lines[i - 1]) {
            i += 1;
        }
        if i > end {
            break;
        }
        let mut j = i;
        while j <= end && !is_blank(&lines[j - 1]) {
            j += 1;
        }
        // 1. String-span merge: the run starts inside one
        // multi-line string span — merge every run inside that span
        // (across blank lines) into a single leaf.
        if let Some((_, se)) = crate::rules::span_containing(&spans, i) {
            let span_end = se.min(end);
            let mut m = span_end;
            while m > i && is_blank(&lines[m - 1]) {
                m -= 1;
            }
            let leaf_end = m;
            let mut leaf_start = i;
            if let Some((ps, _)) = pending_delim {
                leaf_start = leaf_start.min(ps);
            }
            if let Some((ps, _)) = pending {
                leaf_start = leaf_start.min(ps);
            }
            pending = None;
            pending_delim = None;
            out.push(gap_leaf(lines, leaf_start, leaf_end, lang, lexed, profile, show_comments));
            i = leaf_end + 1;
            continue;
        }
        // 2. Delimiter-only run: fold into the previous leaf as a
        // trailer line, or hold it for the next leaf.
        if (i..j).all(|n| crate::rules::is_delimiter_only_line(&lines[n - 1])) {
            if let Some(last) = out.last_mut() {
                last.end_line = j - 1;
            } else {
                pending_delim = Some(match pending_delim {
                    Some((ps, _)) => (ps, j - 1),
                    None => (i, j - 1),
                });
            }
            i = j;
            continue;
        }
        // 3. Ordinary run: the existing comment/code split. A held
        // delimiter run folds into the first leaf this run creates
        // (its start extends back over the delimiter lines).
        let out_len_before = out.len();
        if standalone {
            // Split the run into maximal sub-runs of equal
            // comment-ness.
            let mut k = i;
            while k < j {
                let is_c = gap_comment_line(k, lines, lang, lexed, profile);
                let mut m = k + 1;
                while m < j && gap_comment_line(m, lines, lang, lexed, profile) == is_c {
                    m += 1;
                }
                out.push(gap_leaf(lines, k, m - 1, lang, lexed, profile, true));
                k = m;
            }
        } else if !show_comments {
            // Split into comment/code sub-runs; fold each comment
            // sub-run into the adjacent code leaf, so no comment
            // text appears and every line stays covered. The caller
            // guarantees the gap holds at least one code line (see
            // `outline_profile`), so every comment sub-run finds a
            // code leaf to fold into.
            let mut k = i;
            while k < j {
                let is_c = gap_comment_line(k, lines, lang, lexed, profile);
                let mut m = k + 1;
                while m < j && gap_comment_line(m, lines, lang, lexed, profile) == is_c {
                    m += 1;
                }
                if is_c {
                    if let Some(last) = out.last_mut() {
                        last.end_line = m - 1;
                    } else {
                        // No code leaf yet: accumulate into the
                        // pending span (keep the earliest start,
                        // extend to the latest end) so the first
                        // code leaf covers every comment run before
                        // it, even across blank lines.
                        pending = Some(match pending {
                            Some((ps, _)) => (ps, m - 1),
                            None => (k, m - 1),
                        });
                    }
                } else {
                    let leaf_start = pending.map(|(ps, _)| ps).unwrap_or(k);
                    pending = None;
                    out.push(gap_leaf(lines, leaf_start, m - 1, lang, lexed, profile, false));
                }
                k = m;
            }
        } else {
            out.push(gap_leaf(lines, i, j - 1, lang, lexed, profile, true));
        }
        if out.len() > out_len_before {
            if let Some((ps, _)) = pending_delim.take() {
                if let Some(leaf) = out.get_mut(out_len_before) {
                    leaf.start_line = leaf.start_line.min(ps);
                }
            }
        }
        i = j;
    }
    // A trailing comment run with no following code in this gap:
    // fold it into the last code leaf (there is one — the caller
    // guarantees a code line in the gap).
    if let Some((_, pe)) = pending {
        if let Some(last) = out.last_mut() {
            last.end_line = pe;
        }
    }
    // A held delimiter span with no leaf at all: the gap held only
    // delimiter runs. The caller folds it into a neighbour (or
    // keeps one leaf). A held span alongside leaves cannot happen:
    // the first leaf created consumes it (see step 3 above).
    let delim = if out.is_empty() { pending_delim } else { None };
    (out, delim)
}

/// True when the line span holds at least one code line (a
/// non-blank line that is not entirely a comment). Used by
/// `outline_profile` in comments-dropped mode to decide whether a gap
/// can be folded into a neighbouring section instead of getting
/// gap leaves.
fn gap_has_code(lines: &[String], start: usize, end: usize, lang: &str, lexed: &Lexed, profile: &CompiledProfile) -> bool {
    (start..=end).any(|n| !is_blank(&lines[n - 1]) && !gap_comment_line(n, lines, lang, lexed, profile))
}

/// One gap leaf for a line span: a maximal non-blank run, or one
/// comment/code sub-run of it in standalone mode.
fn gap_leaf(lines: &[String], start: usize, end: usize, lang: &str, lexed: &Lexed, profile: &CompiledProfile, show_comments: bool) -> Section {
    let top_of_file = start == 1;
    let (kind, synthetic, gap) = gap_kind(lines, start, end, lang, top_of_file, lexed);
    // A shebang line never describes a section (P1 rule); use
    // the next line of the run for the description instead. In
    // comments-dropped mode: the description must also come from a code
    // line, never a folded-in comment line.
    let desc_line = (start..=end).find(|&n| {
        !is_blank(&lines[n - 1])
            && !lines[n - 1].trim_start().starts_with("#!")
            && (show_comments || !gap_comment_line(n, lines, lang, lexed, profile))
    }).unwrap_or(start);
    let desc = normalize_ws(&lines[desc_line - 1]);
    let mut section = Section::new(&kind, &desc, start, end);
    section.synthetic = synthetic;
    section.gap = gap;
    // Members: one entry per declaration-like line in the run, so
    // the grouped lines are recoverable (Round C): every non-blank
    // line that is not a folded-in comment line (in
    // comments-dropped mode a comment line never describes the
    // leaf, per the description search above) and not a shebang
    // line. A comment line kept in show-comments mode is a member
    // with kind "comment".
    section.members = (start..=end)
        .filter(|&n| {
            !is_blank(&lines[n - 1])
                && !lines[n - 1].trim_start().starts_with("#!")
                && (show_comments || !gap_comment_line(n, lines, lang, lexed, profile))
        })
        .map(|n| crate::model::Member {
            line: n,
            text: normalize_ws(&lines[n - 1]),
            kind: if gap_comment_line(n, lines, lang, lexed, profile) {
                "comment".to_string()
            } else {
                kind.clone()
            },
        })
        .collect();
    section
}

/// True when line `n` (1-based) is entirely a comment: a line
/// comment (or one-line block comment) for the language, or a line
/// of a multi-line block comment from the lexer (an interior line,
/// or an opener/closer line with no code on it — judged from the
/// profile's block delimiters, so a code line carrying a trailing
/// comment is not comment-only).
fn gap_comment_line(
    n: usize,
    lines: &[String],
    lang: &str,
    lexed: &Lexed,
    profile: &CompiledProfile,
) -> bool {
    // A shebang line is code, not a comment (same convention as
    // `gap_leaf`'s description search, which never describes a
    // section with a `#!` line).
    if lines[n - 1].trim_start().starts_with("#!") {
        return false;
    }
    if crate::rules::is_comment_line(&lines[n - 1], lang) {
        return true;
    }
    let t = lines[n - 1].trim();
    let open = profile.profile.block_comment_open.as_deref();
    let close = profile.profile.block_comment_close.as_deref();
    lexed.block_spans.iter().any(|&(s, e)| {
        (n > s && n < e)
            || (n == s && open.map(|o| t.starts_with(o)).unwrap_or(false))
            || (n == e && e > s && close.map(|c| t == c).unwrap_or(false))
    })
}

// ---------------------------------------------------------------------
// Entry point.
// ---------------------------------------------------------------------

/// Merge an `if`/`elseif`/`else` chain (and a `try`/`catch`/`finally`
/// chain) into a single section: extend the head's `end` to the last
/// branch's `end`, so the branches nest under it via the normal
/// nesting stack (their spans fall inside the extended head span).
/// Runs after `compute_end` (ends are assigned) and before nesting.
///
/// Only contiguous chains merge: every line between the previous
/// decl's end and the next branch's line must be blank, so a branch
/// separated from its head by code or a comment stays a sibling.
/// `switch`/`case`/`default` are untouched (cases already nest
/// inside the switch's braces). The head keeps its kind (`if` /
/// `try`); the branches keep theirs (`elseif` / `else` / `catch` /
/// `finally`).
///
/// Partition-safe: the extended head span exactly covers what the
/// branches covered, and `verify_tree` counts a parent's lines
/// outside its children as the parent's own lines, so the head's
/// own body lines stay covered once.
fn merge_control_chains(decls: &mut [RawDecl], lines: &[String]) {
    let mut i = 0;
    while i < decls.len() {
        // Branch kinds that may follow this head. `try` may go
        // directly to `finally`, or to `catch` (possibly several)
        // then optionally `finally`.
        let (branches, allow_finally): (&[&str], bool) = match decls[i].kind.as_str() {
            "if" => (&["elseif", "else"], false),
            "try" => (&["catch"], true),
            _ => {
                i += 1;
                continue;
            }
        };
        let mut end = decls[i].end;
        let mut j = i + 1;
        while j < decls.len() {
            // Skip decls nested inside the current span (their line
            // is within the chain's end so far); the first decl
            // starting after `end` is the candidate branch. A plain
            // `decls[i + 1]` check is wrong here: nested decls
            // inside the head's body sit between the head and its
            // branch in the flat list.
            while j < decls.len() && decls[j].line <= end {
                j += 1;
            }
            if j >= decls.len() {
                break;
            }
            let k = decls[j].kind.as_str();
            let is_branch = branches.contains(&k) || (allow_finally && k == "finally");
            if !is_branch {
                break;
            }
            // Contiguous: the branch starts after the previous
            // decl's end, with only blank lines between.
            let contiguous =
                decls[j].line > end && (end + 1..decls[j].line).all(|n| is_blank(&lines[n]));
            if !contiguous {
                break;
            }
            end = decls[j].end;
            // After an `else` or a `finally` the chain is closed.
            if k == "else" || k == "finally" {
                break;
            }
        }
        if end != decls[i].end {
            decls[i].end = end;
        }
        i += 1;
    }
}

/// Outline a file with a compiled profile. Falls back to the
/// generic tier when the profile matches no declarations — never an
/// empty outline for a non-empty file.
pub fn outline_profile(source: &str, profile: &CompiledProfile, opts: &Tier2Options) -> Tier2Outcome {
    let lines = normalize_lines(source);
    let fallback = |reason: &'static str| -> Tier2Outcome {
        let t3 = crate::tier3::outline_generic(
            source,
            &crate::tier3::Tier3Options {
                lang: opts.lang.clone(),
                max_section_lines: opts.max_section_lines,
                merge_run_min: opts.merge_run_min,
                show_comments: opts.show_comments,
            },
        );
        Tier2Outcome {
            sections: t3.sections,
            splits: t3.splits,
            merges: t3.merges,
            tier: Tier::Generic,
            fallback: true,
            fallback_reason: Some(reason),
        }
    };
    if lines.iter().all(|l| is_blank(l)) {
        return Tier2Outcome {
            sections: Vec::new(),
            splits: 0,
            merges: 0,
            tier: Tier::Profile,
            fallback: false,
            fallback_reason: None,
        };
    }
    let lexed = lex_source(&lines, profile);
    let mut decls = find_decls(profile, &lexed);
    if decls.is_empty() {
        return fallback("no-sections");
    }
    for idx in 0..decls.len() {
        let mut d = decls[idx].clone();
        d.end = compute_end(&d, &decls, &lexed, &lines, profile);
        decls[idx] = d;
    }
    // PowerShell prototype: parameters as child sections of `param(...)`.
    add_param_decls(&mut decls, &lexed, profile);
    // Control-flow chains: an `if`/`elseif`/`else` (or
    // `try`/`catch`/`finally`) chain is one section, the branches
    // nesting under the head.
    merge_control_chains(&mut decls, &lines);
    // Nesting: parents precede children (decls are in line order).
    let mut parent: Vec<Option<usize>> = vec![None; decls.len()];
    let mut stack: Vec<usize> = Vec::new();
    for idx in 0..decls.len() {
        while let Some(&top) = stack.last() {
            if decls[top].end < decls[idx].line || decls[top].end < decls[idx].end {
                stack.pop();
            } else {
                break;
            }
        }
        parent[idx] = stack.last().copied();
        stack.push(idx);
    }
    for d in decls.iter_mut() {
        attach_comment(d, &lines, &lexed, profile, opts.standalone_comments, opts.show_comments);
    }
    // Arena build (children have higher indices than parents).
    struct Arena {
        section: Section,
        children: Vec<usize>,
    }
    let mut arena: Vec<Arena> = Vec::with_capacity(decls.len());
    let mut roots: Vec<usize> = Vec::new();
    for (idx, d) in decls.iter().enumerate() {
        let desc = lines.get(d.line).map(|l| normalize_ws(l)).unwrap_or_default();
        let mut section = Section::new(&d.kind, &desc, d.start + 1, d.end + 1);
        section.comment = d.comment.clone();
        arena.push(Arena { section, children: Vec::new() });
        match parent[idx] {
            Some(p) => arena[p].children.push(idx),
            None => roots.push(idx),
        }
    }
    let mut built: Vec<Option<Section>> = Vec::with_capacity(arena.len());
    built.resize_with(arena.len(), || None);
    for idx in (0..arena.len()).rev() {
        let mut node = arena[idx].section.clone();
        let child_idxs = std::mem::take(&mut arena[idx].children);
        // Defensive: skip a missing child slot instead of panicking
        // (arena indices are assigned by construction, so this
        // cannot happen on a well-formed build).
        node.children = child_idxs
            .into_iter()
            .filter_map(|c| built.get_mut(c).and_then(|b| b.take()))
            .collect();
        built[idx] = Some(node);
    }
    let mut sections: Vec<Section> =
        roots.into_iter().filter_map(|r| built[r].take()).collect();
    // Top-level gap filling.
    let total = lines.len();
    sections.sort_by_key(|s| s.start_line);
    let mut out: Vec<Section> = Vec::new();
    let mut cursor = 1usize;
    for mut s in sections {
        if s.start_line > cursor {
            if !opts.show_comments && !gap_has_code(&lines, cursor, s.start_line - 1, &opts.lang, &lexed, profile) {
                // Comment-only (or blank-only) gap: fold it into a
                // neighbouring section instead of a `comment`
                // section, so the lines stay covered (partition
                // rule) without appearing in the outline. A
                // blank-only gap folds nowhere: the section keeps
                // its own start line (a blank line is not a header
                // line). A comment run adjacent to the previous
                // section's end and separated by a blank from this
                // section folds into the previous section as
                // trailer lines; every other comment-only gap folds
                // into this section (the separator case stays folded
                // forward).
                if let Some(first) =
                    (cursor..s.start_line).find(|&n| !is_blank(&lines[n - 1]))
                {
                    let last = (cursor..s.start_line)
                        .rev()
                        .find(|&n| !is_blank(&lines[n - 1]))
                        .unwrap();
                    let adj_prev =
                        out.last().map(|p| p.end_line + 1 == first).unwrap_or(false);
                    let adj_next = last + 1 == s.start_line;
                    if adj_prev && !adj_next {
                        if let Some(prev) = out.last_mut() {
                            prev.end_line = last;
                        }
                    } else {
                        s.start_line = first;
                    }
                }
                // else: blank-only gap — leave the start alone.
            } else {
                let (leaves, delim) = gap_leaves(&lines, cursor, s.start_line - 1, &opts.lang, &lexed, opts.standalone_comments, opts.show_comments, profile);
                if let Some((ds, de)) = delim {
                    // The gap held only delimiter lines: fold them
                    // into the previous section as trailer lines,
                    // or into this section as header lines when
                    // there is no previous section.
                    if let Some(prev) = out.last_mut() {
                        prev.end_line = de;
                    } else {
                        s.start_line = s.start_line.min(ds);
                    }
                }
                out.extend(leaves);
            }
        }
        cursor = s.end_line + 1;
        out.push(s);
    }
    if cursor <= total {
        if !opts.show_comments && !gap_has_code(&lines, cursor, total, &opts.lang, &lexed, profile) {
            // Trailing comment-only gap: fold it into the last
            // section as trailer lines ONLY when it is contiguous
            // with the section (no blank line between the section
            // end and the first comment line). A separated trailing
            // comment is its own `comment` leaf instead (gap leaves
            // with comments shown, so the lines stay covered).
            // (If the file has no sections at all — only comments —
            // there is nothing to fold into, and the gap leaves are
            // the outline.)
            let first = (cursor..=total).find(|&n| !is_blank(&lines[n - 1]));
            let contiguous = match (first, out.last()) {
                (Some(f), Some(last)) => f == last.end_line + 1,
                _ => false,
            };
            if contiguous {
                if let Some(last) = out.last_mut() {
                    if let Some(n) = (cursor..=total).rev().find(|&n| !is_blank(&lines[n - 1])) {
                        last.end_line = n;
                    }
                }
            } else {
                // The gap held only comment lines but is separated
                // from the last section: its own `comment` leaves
                // (gap leaves with comments shown, so the lines
                // stay covered).
                let (leaves, delim) = gap_leaves(&lines, cursor, total, &opts.lang, &lexed, opts.standalone_comments, true, profile);
                if let Some((ds, de)) = delim {
                    // A delimiter-only gap cannot reach this branch
                    // (a delimiter line is a code line), but stay
                    // total anyway: keep one leaf for the span (see
                    // the trailing-gap note below — a trailing
                    // delimiter is never the last section's trailer).
                    out.push(gap_leaf(&lines, ds, de, &opts.lang, &lexed, profile, true));
                }
                out.extend(leaves);
            }
        } else {
            let (leaves, delim) = gap_leaves(&lines, cursor, total, &opts.lang, &lexed, opts.standalone_comments, opts.show_comments, profile);
            if let Some((ds, de)) = delim {
                // The trailing gap held only delimiter lines: keep
                // one leaf for them instead of folding them into the
                // last section. The last section already ends at its
                // own closer (by construction, in both tiers), so a
                // trailing delimiter closes an enclosing construct
                // or is stray noise — folding it in would extend the
                // section past its own closer (the range bug the
                // paren-group test pins). One leaf also means the
                // outline is never empty for a non-empty gap.
                out.push(gap_leaf(&lines, ds, de, &opts.lang, &lexed, profile, true));
            }
            out.extend(leaves);
        }
    }
    let counts = postprocess(&mut out, &lines, opts.max_section_lines, opts.merge_run_min, opts.standalone_comments);
    Tier2Outcome {
        sections: out,
        splits: counts.splits,
        merges: counts.merges,
        tier: Tier::Profile,
        fallback: false,
        fallback_reason: None,
    }
}

/// Outline a file from raw profile TOML text (convenience wrapper
/// for the old stub API). Returns an empty tree when the profile
/// does not parse.
pub fn outline_with_profile(source: &str, profile_toml: &str) -> Vec<crate::model::Section> {
    match CompiledProfile::compile(profile_toml) {
        Ok(profile) => outline_profile(source, &profile, &Tier2Options::default()).sections,
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::flatten;
    use crate::rules::verify_tree;

    fn opts(lang: &str) -> Tier2Options {
        // Tests here exercise the comment machinery, so they opt
        // into comments; the drop-by-default is covered by
        // comments_dropped_by_default_and_restored_by_show_comments.
        Tier2Options { lang: lang.to_string(), show_comments: true, ..Tier2Options::default() }
    }

    fn fixture(lang: &str, file: &str) -> String {
        let path = format!("{}/fixtures/{lang}/{file}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("fixture must exist: {path}"))
    }

    fn outline_source(source: &str, lang: &str) -> Tier2Outcome {
        let profile = embedded_profiles().for_lang(lang).unwrap_or_else(|| panic!("no profile for {lang}"));
        outline_profile(source, &profile, &opts(lang))
    }

    fn check_ok(outcome: &Tier2Outcome, source: &str) {
        let lines = normalize_lines(source);
        assert!(
            verify_tree(&outcome.sections, lines.len(), &lines).is_ok(),
            "partition/range violation: {:?}",
            verify_tree(&outcome.sections, lines.len(), &lines)
        );
    }

    fn kinds(sections: &[Section]) -> Vec<String> {
        let mut flat = Vec::new();
        flatten(sections, &mut flat);
        flat.iter().map(|s| s.kind.clone()).collect()
    }

    fn descs(sections: &[Section]) -> Vec<String> {
        let mut flat = Vec::new();
        flatten(sections, &mut flat);
        flat.iter().map(|s| s.description.clone()).collect()
    }

    // -----------------------------------------------------------------
    // Profile loading.
    // -----------------------------------------------------------------

    #[test]
    fn embedded_profiles_load_all_nineteen() {
        let set = embedded_profiles();
        assert!(set.errors.is_empty(), "embedded profile errors: {:?}", set.errors);
        assert_eq!(
            set.ids(),
            vec![
                "c", "clojure", "cpp", "dockerfile", "go", "hcl", "java", "javascript",
                "julia", "kotlin", "make", "perl", "powershell", "protobuf", "python",
                "ruby", "rust", "shell", "typescript",
            ]
        );
        for id in set.ids() {
            assert!(set.for_lang(id).is_some());
        }
    }

    #[test]
    fn malformed_profiles_are_rejected() {
        // Bad TOML.
        assert!(CompiledProfile::compile("id = [unclosed").is_err());
        // Bad regex.
        assert!(CompiledProfile::compile(
            "id = \"x\"\nblock_style = \"braces\"\n[[declaration]]\nkind = \"fn\"\npattern = \"^(\"\n"
        )
        .is_err());
        // Unknown block style.
        assert!(CompiledProfile::compile(
            "id = \"x\"\nblock_style = \"sideways\"\n[[declaration]]\nkind = \"fn\"\npattern = \"^fn\"\n"
        )
        .is_err());
        // Name group that does not exist.
        assert!(CompiledProfile::compile(
            "id = \"x\"\nblock_style = \"braces\"\n[[declaration]]\nkind = \"fn\"\npattern = \"^fn (?P<name>\\\\w+)\"\nname_group = \"nope\"\n"
        )
        .is_err());
        // No declarations at all.
        assert!(CompiledProfile::compile("id = \"x\"\nblock_style = \"braces\"\n").is_err());
        // Two-char block bracket.
        assert!(CompiledProfile::compile(
            "id = \"x\"\nblock_style = \"braces\"\nblock_open = \"{{\" \n[[declaration]]\nkind = \"fn\"\npattern = \"^fn\"\n"
        )
        .is_err());
    }

    #[test]
    fn load_dir_overrides_and_skips_malformed() {
        let dir = std::env::temp_dir().join("rrg-test-profiles-1");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("klingon.toml"),
            "id = \"klingon\"\nblock_style = \"braces\"\n[[declaration]]\nkind = \"fn\"\npattern = \"^Qapla' (?P<name>[A-Za-z]+)\"\nname_group = \"name\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("broken.toml"), "id = \n").unwrap();
        std::fs::write(dir.join("notes.txt"), "not a profile\n").unwrap();
        let mut set = ProfileSet::empty();
        set.load_dir(&dir);
        assert_eq!(set.errors.len(), 1, "expected one malformed-profile error, got {:?}", set.errors);
        assert!(set.errors[0].contains("broken.toml"));
        assert!(set.has_profile("klingon"));
        // Missing directory is silently ignored.
        let mut set2 = ProfileSet::empty();
        set2.load_dir(&dir.join("does-not-exist"));
        assert!(set2.errors.is_empty());
        assert!(set2.ids().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn profile_matches_by_path() {
        let set = embedded_profiles();
        assert_eq!(set.for_path("src/Makefile").unwrap().profile.id, "make");
        assert_eq!(set.for_path("Dockerfile").unwrap().profile.id, "dockerfile");
        assert_eq!(set.for_path("x.tf").unwrap().profile.id, "hcl");
        assert_eq!(set.for_path("x.proto").unwrap().profile.id, "protobuf");
        assert_eq!(set.for_path("x.jl").unwrap().profile.id, "julia");
        assert!(set.for_path("x.zzz").is_none());
    }

    // -----------------------------------------------------------------
    // Lexer-aware matching.
    // -----------------------------------------------------------------

    #[test]
    fn braces_in_strings_and_comments_do_not_open_blocks() {
        let src = "fn f() {\n    let s = \"} { not a block {\";\n    // } closing comment {\n    let t = r#\"{\"#;\n}\n\nfn g() {\n}\n";
        let o = outline_source(src, "rust");
        check_ok(&o, src);
        assert_eq!(o.tier, Tier::Profile);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let fns: Vec<&&Section> = flat.iter().filter(|s| s.kind == "fn").collect();
        assert_eq!(fns.len(), 2);
        assert_eq!((fns[0].start_line, fns[0].end_line), (1, 5));
        assert_eq!((fns[1].start_line, fns[1].end_line), (7, 8));
    }

    #[test]
    fn template_literal_braces_are_code_but_balanced() {
        let src = "const f = () => {\n  const s = `a ${ {x: 1} } b`;\n  return s;\n};\n";
        let o = outline_source(src, "javascript");
        check_ok(&o, src);
        let d = descs(&o.sections);
        assert!(d.iter().any(|x| x.contains("const f = ")), "{d:?}");
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let fsec = flat.iter().find(|s| s.description.contains("const f")).unwrap();
        assert_eq!((fsec.start_line, fsec.end_line), (1, 4));
    }

    #[test]
    fn heredoc_content_does_not_close_blocks() {
        let src = "#!/bin/bash\nrun() {\n  cat <<'EOF'\n  a } brace and fi word\n  EOF\n  echo done\n}\n";
        let o = outline_source(src, "shell");
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let run = flat.iter().find(|s| s.description.starts_with("run()")).unwrap();
        assert_eq!((run.start_line, run.end_line), (2, 7));
    }

    #[test]
    fn continuation_lines_are_not_declaration_starts() {
        let src = "x = foo(\n    1,\n    2)\n\ndef bar():\n    return x\n";
        let o = outline_source(src, "python");
        check_ok(&o, src);
        let d = descs(&o.sections);
        assert!(d.iter().any(|x| x == "def bar():"), "{d:?}");
        // `def bar` is top-level, not nested inside the `x =` line.
        assert_eq!(o.sections.len(), 2);
        assert_eq!(o.sections[1].description, "def bar():");
    }

    #[test]
    fn end_keyword_matching_skips_inner_blocks() {
        let src = "class Parser\n  def next_token\n    if @pos >= 1\n      return nil\n    end\n    tok = 1\n    tok\n  end\nend\n";
        let o = outline_source(src, "ruby");
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let m = flat.iter().find(|s| s.description.contains("def next_token")).unwrap();
        assert_eq!((m.start_line, m.end_line), (2, 8));
        let class = flat.iter().find(|s| s.kind == "class").unwrap();
        assert_eq!((class.start_line, class.end_line), (1, 9));
    }

    #[test]
    fn ruby_modifier_if_does_not_open_a_block() {
        let src = "def check(x)\n  return nil if x.nil?\n  x\nend\n";
        let o = outline_source(src, "ruby");
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let m = flat.iter().find(|s| s.description.contains("def check")).unwrap();
        assert_eq!((m.start_line, m.end_line), (1, 4));
    }

    #[test]
    fn endless_ruby_method_does_not_swallow_next_def() {
        let src = "def foo = 42\n\ndef bar\n  1\nend\n";
        let o = outline_source(src, "ruby");
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let fns: Vec<&&Section> = flat.iter().filter(|s| s.kind == "fn").collect();
        assert_eq!(fns.len(), 2);
        assert_eq!((fns[0].start_line, fns[0].end_line), (1, 1));
        assert_eq!((fns[1].start_line, fns[1].end_line), (3, 5));
    }

    #[test]
    fn headings_style_nests_by_level() {
        let toml = r#"
id = "md-test"
extensions = ["md"]
block_style = "headings"
[[declaration]]
kind = "heading"
pattern = '^(?P<name>#{1,6})\s+.*$'
name_group = "name"
level_group = "name"
"#;
        let profile = CompiledProfile::compile(toml).unwrap();
        let src = "# Title\n\nintro\n\n## One\n\nbody one\n\n### Deep\n\ndeep body\n\n## Two\n\nbody two\n";
        let o = outline_profile(src, &profile, &opts("md-test"));
        check_ok(&o, src);
        assert_eq!(o.tier, Tier::Profile);
        assert_eq!(o.sections.len(), 1);
        assert_eq!(o.sections[0].description, "# Title");
        assert_eq!((o.sections[0].start_line, o.sections[0].end_line), (1, 15));
        let subs: Vec<&Section> =
            o.sections[0].children.iter().filter(|s| s.kind == "heading").collect();
        assert_eq!(subs.len(), 2);
        assert_eq!(subs[0].description, "## One");
        assert_eq!(subs[1].description, "## Two");
        let deep: Vec<&Section> =
            subs[0].children.iter().filter(|s| s.kind == "heading").collect();
        assert_eq!(deep.len(), 1);
        assert_eq!(deep[0].description, "### Deep");
    }

    #[test]
    fn tags_style_matches_open_and_close_tags() {
        let toml = r#"
id = "html-test"
extensions = ["html"]
block_style = "tags"
[[declaration]]
kind = "element"
pattern = '^\s*<(?P<name>[A-Za-z][A-Za-z0-9]*)'
name_group = "name"
"#;
        let profile = CompiledProfile::compile(toml).unwrap();
        let src = "<div>\n  <p>hello</p>\n  <p>world</p>\n</div>\n";
        let o = outline_profile(src, &profile, &opts("html-test"));
        check_ok(&o, src);
        assert_eq!(o.tier, Tier::Profile);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let div = flat.iter().find(|s| s.description == "<div>").unwrap();
        assert_eq!((div.start_line, div.end_line), (1, 4));
        assert_eq!(div.children.len(), 2);
    }

    #[test]
    fn c_function_pattern_does_not_claim_if_statements() {
        let src = "int f(int x) {\n    if (x > 0) {\n        return 1;\n    }\n    return 0;\n}\n";
        let o = outline_source(src, "c");
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let fns: Vec<&&Section> = flat.iter().filter(|s| s.kind == "fn").collect();
        assert_eq!(fns.len(), 1);
        assert_eq!((fns[0].start_line, fns[0].end_line), (1, 6));
    }

    /// PowerShell `param(...)` is a paren group with no braces: the
    /// section must end at its closing paren, not swallow the next
    /// block's first `{`. (powershell-root-outline experiment: on
    /// pp.ps1 the unpatched `brace_end` stretched `param(` over
    /// lines 21-118 instead of 21-77.)
    #[test]
    fn paren_group_declaration_ends_at_its_closer() {
        let toml = r##"
id = "ps-test"
extensions = ["ps1"]
line_comment = "#"
block_style = "braces"
[[string]]
open = "\""
close = "\""
escape = "`"
[[declaration]]
kind = "param"
pattern = '^\s*param\s*\('
[[declaration]]
kind = "if"
pattern = '^\s*if\s*\(.*\{'
"##;
        let profile = CompiledProfile::compile(toml).unwrap();
        let src = "param(\n    [string]$Name\n)\n\n$x = 1\n\nif ($Name) {\n    Write-Host $Name\n}\n\nfunction f {\n    param([string]$Who)\n    if ($Who) {\n        Write-Host $Who\n    }\n}\n";
        let o = outline_profile(src, &profile, &opts("ps-test"));
        check_ok(&o, src);
        assert_eq!(o.tier, Tier::Profile);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let params: Vec<&&Section> = flat.iter().filter(|s| s.kind == "param").collect();
        assert_eq!(params.len(), 2);
        assert_eq!((params[0].start_line, params[0].end_line), (1, 3));
        // A one-line param inside a function body is one line, not
        // the rest of the enclosing block (blockless_end bound).
        assert_eq!((params[1].start_line, params[1].end_line), (12, 12));
        let ifs: Vec<&&Section> = flat.iter().filter(|s| s.kind == "if").collect();
        assert_eq!(ifs.len(), 2);
        assert_eq!((ifs[0].start_line, ifs[0].end_line), (7, 9));
        assert_eq!((ifs[1].start_line, ifs[1].end_line), (13, 15));
    }

    /// A `} elseif {` / `} else {` line closes the previous block
    /// and opens the next one: the shared line belongs to the next
    /// node, and each node contains its own body. The chain is one
    /// section: the head `if` spans the whole chain and the branches
    /// nest under it (parent/children, not siblings).
    #[test]
    fn else_chain_shared_lines_belong_to_next_node() {
        let toml = r##"
id = "ps-test"
extensions = ["ps1"]
line_comment = "#"
block_style = "braces"
[[string]]
open = "\""
close = "\""
escape = "`"
[[declaration]]
kind = "if"
pattern = '^\s*if\s*\(.*\{'
[[declaration]]
kind = "elseif"
pattern = '^\s*\}\s*elseif\s*\(.*\{'
[[declaration]]
kind = "else"
pattern = '^\s*\}\s*else\s*\{'
"##;
        let profile = CompiledProfile::compile(toml).unwrap();
        let src = "if ($a) {\n    one\n} elseif ($b) {\n    two\n} else {\n    three\n}\n";
        let o = outline_profile(src, &profile, &opts("ps-test"));
        check_ok(&o, src);
        // One root: the `if` spanning the whole chain.
        assert_eq!(o.sections.len(), 1);
        let head = &o.sections[0];
        assert_eq!(head.kind, "if");
        assert_eq!((head.start_line, head.end_line), (1, 7));
        assert_eq!(head.children.len(), 2);
        assert_eq!(head.children[0].kind, "elseif");
        assert_eq!((head.children[0].start_line, head.children[0].end_line), (3, 4));
        assert_eq!(head.children[1].kind, "else");
        assert_eq!((head.children[1].start_line, head.children[1].end_line), (5, 7));
    }

    #[test]
    fn doc_comment_attaches_and_license_does_not() {
        let src = "/// Does the thing.\npub fn work() {\n}\n\n// Copyright 2026 Someone.\n// Licensed under the MIT license.\npub fn other() {\n}\n";
        let o = outline_source(src, "rust");
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let work = flat.iter().find(|s| s.description.contains("fn work")).unwrap();
        assert_eq!(work.comment.as_deref(), Some("Does the thing."));
        assert_eq!(work.start_line, 1);
        let other = flat.iter().find(|s| s.description.contains("fn other")).unwrap();
        assert_eq!(other.comment, None);
    }

    #[test]
    fn standalone_comments_make_ps_comment_its_own_section() {
        // Mirrors the pp.ps1 shape: a `#0.3| ...` comment directly
        // below assignment lines and directly above its `if`, with
        // no blank line anywhere in the run. With standalone
        // comments on, the comment is its own `comment` section
        // (split out of the gap run) and the `if` carries no
        // annotation; with the flag off it attaches as before.
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        let src = "$configFileName = \"pp_settings.json\"\n$more = 1\n#0.3| Set Configuration\nif ($configFilePath) {\n    Write-Host ok\n}\n";
        let o = outline_profile(
            src,
            &profile,
            &Tier2Options { standalone_comments: true, ..opts("powershell") },
        );
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let comment = flat.iter().find(|s| s.kind == "comment").expect("comment section");
        assert_eq!((comment.start_line, comment.end_line), (3, 3));
        let ifs = flat.iter().find(|s| s.kind == "if").expect("if section");
        assert_eq!(ifs.comment, None, "no annotation in standalone mode");
        assert_eq!(ifs.start_line, 4);
        let o = outline_profile(src, &profile, &opts("powershell"));
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        assert!(flat.iter().all(|s| s.kind != "comment" || s.start_line != 3), "no comment section at L3 by default");
        let ifs = flat.iter().find(|s| s.kind == "if").expect("if section");
        assert_eq!(ifs.comment.as_deref(), Some("0.3| Set Configuration"));
    }

    #[test]
    fn show_comments_drops_annotations_and_comment_sections() {
        // Same fixture shape as the standalone test, with
        // comments dropped: the `#0.3| ...` comment leaves no trace
        // at all — no `comment` section, no annotation on the `if`
        // — while the `if` still covers the comment line as a
        // header line (partition rule) and the assignment lines
        // above it stay a plain `code` leaf.
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        let src = "$configFileName = \"pp_settings.json\"\n$more = 1\n#0.3| Set Configuration\nif ($configFilePath) {\n    Write-Host ok\n}\n";
        let o = outline_profile(
            src,
            &profile,
            &Tier2Options { show_comments: false, ..opts("powershell") },
        );
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        assert!(flat.iter().all(|s| s.kind != "comment"), "no comment sections");
        assert!(flat.iter().all(|s| s.comment.is_none()), "no annotations");
        let ifs = flat.iter().find(|s| s.kind == "if").expect("if section");
        assert_eq!(ifs.start_line, 3, "if covers its comment as a header line");
        let code = flat.iter().find(|s| s.kind == "code").expect("code leaf");
        assert_eq!((code.start_line, code.end_line), (1, 2));
        // A license-style block comment split by blank lines
        // before the first code line: every comment run folds into
        // the one code leaf, so no line is left uncovered (the
        // pending span must accumulate, not reset per run).
        let src = "<#\n  File: x.ps1\n\n  Copyright 2025\n\n  Licensed under the Apache License.\n#>\n[CmdletBinding()]\nparam(\n)\n";
        let o = outline_profile(
            src,
            &profile,
            &Tier2Options { show_comments: false, ..opts("powershell") },
        );
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        assert!(flat.iter().all(|s| s.kind != "comment"), "no comment sections");
        assert!(flat.iter().all(|s| s.comment.is_none()), "no annotations");
        let code = flat.iter().find(|s| s.kind == "code").expect("code leaf");
        assert_eq!(code.start_line, 1, "code leaf covers the whole header block");
        assert_eq!(code.description, "[CmdletBinding()]");
    }

    // -----------------------------------------------------------------
    // Round B: gap/fill overhaul — fold fixes (ASSUMPTIONS item 107).
    // Mirrors of the tier1 fold tests, on the PowerShell profile.
    // -----------------------------------------------------------------

    #[test]
    fn blank_gap_does_not_extend_section_start() {
        // P1-6 / R16 (tier2 mirror): blank lines between two
        // functions must not extend the second function's start
        // onto the preceding blank line.
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        let src = "function A {\n    Write-Host a\n}\n\n\nfunction B {\n    Write-Host b\n}\n";
        let o = outline_profile(
            src,
            &profile,
            &Tier2Options { show_comments: false, ..opts("powershell") },
        );
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let b = flat.iter().find(|s| s.description == "function B {").expect("function B");
        assert_eq!(b.start_line, 6, "function B must start on its own line");
        let a = flat.iter().find(|s| s.description == "function A {").expect("function A");
        assert_eq!((a.start_line, a.end_line), (1, 3));
    }

    #[test]
    fn trailing_comments_do_not_extend_section_end() {
        // P1-3 (tier2 mirror): trailing comments separated from the
        // last section by a blank line are their own `comment` leaf.
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        let src = "function A {\n    Write-Host a\n}\n\n# trailing note\n# more notes\n";
        let o = outline_profile(
            src,
            &profile,
            &Tier2Options { show_comments: false, ..opts("powershell") },
        );
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let a = flat.iter().find(|s| s.description == "function A {").expect("function A");
        assert_eq!((a.start_line, a.end_line), (1, 3), "trailing comments must not extend the fn");
        let comment = flat.iter().find(|s| s.kind == "comment").expect("trailing comment leaf");
        assert_eq!((comment.start_line, comment.end_line), (5, 6));
    }

    #[test]
    fn contiguous_trailing_comment_still_folds_into_section() {
        // Mirror: no blank line, so the trailing comment still
        // folds into the section as trailer lines.
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        let src = "function A {\n    Write-Host a\n}\n# trailing note\n";
        let o = outline_profile(
            src,
            &profile,
            &Tier2Options { show_comments: false, ..opts("powershell") },
        );
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let a = flat.iter().find(|s| s.description == "function A {").expect("function A");
        assert_eq!((a.start_line, a.end_line), (1, 4));
        assert!(flat.iter().all(|s| s.kind != "comment"), "no comment section when contiguous");
    }

    #[test]
    fn shebang_counts_as_code_not_comment() {
        // A shebang line is code, not a comment: it must not be
        // folded into the following section as a header line.
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        let src = "#!/usr/bin/env pwsh\n\nfunction A {\n    Write-Host a\n}\n";
        let o = outline_profile(
            src,
            &profile,
            &Tier2Options { show_comments: false, ..opts("powershell") },
        );
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let a = flat.iter().find(|s| s.description == "function A {").expect("function A");
        assert_eq!(a.start_line, 3, "function A must not absorb the shebang as a header line");
        assert!(
            flat.iter().any(|s| s.start_line == 1 && s.end_line == 1),
            "shebang leaf must exist: {:?}",
            flat.iter().map(|s| (s.kind.as_str(), s.start_line, s.end_line)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn comment_gap_adjacent_to_previous_folds_into_previous() {
        // P4-6 (tier2 mirror): a comment adjacent to the previous
        // section's end and separated by a blank from the next
        // folds into the previous as trailer lines.
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        let src = "function A {\n    Write-Host a\n}\n# trailing note\n\nfunction B {\n    Write-Host b\n}\n";
        let o = outline_profile(
            src,
            &profile,
            &Tier2Options { show_comments: false, ..opts("powershell") },
        );
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let a = flat.iter().find(|s| s.description == "function A {").expect("function A");
        assert_eq!((a.start_line, a.end_line), (1, 4), "trailing comment folds into function A");
        let b = flat.iter().find(|s| s.description == "function B {").expect("function B");
        assert_eq!(b.start_line, 6, "function B must not absorb the comment above the blank");
    }

    #[test]
    fn comment_gap_adjacent_to_next_folds_into_next() {
        // Mirror: separated from the previous by a blank, adjacent
        // to the next — the comment folds into the next section.
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        let src = "function A {\n    Write-Host a\n}\n\n# doc for B\nfunction B {\n    Write-Host b\n}\n";
        let o = outline_profile(
            src,
            &profile,
            &Tier2Options { show_comments: false, ..opts("powershell") },
        );
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let a = flat.iter().find(|s| s.description == "function A {").expect("function A");
        assert_eq!((a.start_line, a.end_line), (1, 3));
        let b = flat.iter().find(|s| s.description == "function B {").expect("function B");
        assert_eq!(b.start_line, 5, "doc comment folds into function B");
    }

    // -----------------------------------------------------------------
    // Round B: gap/fill overhaul — docstring spans + delimiter
    // folds (ASSUMPTIONS items 108-109). Mirrors of the tier1 tests.
    // -----------------------------------------------------------------

    #[test]
    fn module_docstring_is_one_leaf() {
        // P4-1 (tier2 mirror): a module docstring is one leaf, not
        // one section per paragraph (runs inside one multi-line
        // string span merge, keyed off the lexer's string state).
        let profile = embedded_profiles().for_lang("python").expect("python profile");
        let src = "\"\"\"\nPara one.\n\nPara two.\n\nPara three.\n\"\"\"\n\ndef f():\n    pass\n";
        for show in [true, false] {
            let o = outline_profile(
                src,
                &profile,
                &Tier2Options { show_comments: show, ..opts("python") },
            );
            check_ok(&o, src);
            let flat: Vec<&Section> = {
                let mut f = Vec::new();
                flatten(&o.sections, &mut f);
                f
            };
            assert_eq!(flat.len(), 2, "one docstring leaf + fn (show={show}): {flat:?}");
            let doc = &flat[0];
            assert_eq!((doc.start_line, doc.end_line), (1, 7), "docstring is one leaf (show={show})");
            assert_eq!(doc.kind, "comment");
            assert_eq!(flat[1].description, "def f():");
        }
    }

    #[test]
    fn bare_closers_fold_into_neighbours() {
        // P4-3 (tier2 mirror): a blank-separated bare closer
        // (`});`) is not a section of its own — it folds into the
        // neighbouring section as a trailer line.
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        let src = "function A {\n    Write-Host a\n}\n\n});\n\nfunction B {\n    Write-Host b\n}\n";
        let o = outline_profile(src, &profile, &opts("powershell"));
        check_ok(&o, src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        assert!(
            flat.iter().all(|s| s.description != "});"),
            "no bare-closer section: {flat:?}"
        );
        let a = flat.iter().find(|s| s.description == "function A {").expect("function A");
        assert_eq!((a.start_line, a.end_line), (1, 5), "closer folds into function A as a trailer line");
        let b = flat.iter().find(|s| s.description == "function B {").expect("function B");
        assert_eq!(b.start_line, 7);
    }

    #[test]
    fn no_declarations_falls_back_to_generic() {
        let o = outline_source("just some prose\nwith no declarations\n", "rust");
        assert!(o.fallback);
        assert_eq!(o.fallback_reason, Some("no-sections"));
        assert_eq!(o.tier, Tier::Generic);
        assert!(!o.sections.is_empty());
    }

    #[test]
    fn perl_package_contains_its_subs() {
        let src = fixture("perl", "sample.pl");
        let o = outline_source(&src, "perl");
        check_ok(&o, &src);
        let flat: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f
        };
        let pkg = flat.iter().find(|s| s.kind == "package").unwrap();
        assert_eq!(pkg.description, "package Greeter;");
        let subs: Vec<&&Section> = flat.iter().filter(|s| s.kind == "fn").collect();
        assert_eq!(subs.len(), 2);
        assert!(subs.iter().all(|s| s.start_line > pkg.start_line && s.end_line <= pkg.end_line));
    }

    #[test]
    fn clojure_ns_contains_its_forms() {
        let src = fixture("clojure", "sample.clj");
        let o = outline_source(&src, "clojure");
        check_ok(&o, &src);
        let k = kinds(&o.sections);
        assert!(k.contains(&"namespace".to_string()), "{k:?}");
        assert!(k.contains(&"fn".to_string()), "{k:?}");
        assert!(k.contains(&"macro".to_string()), "{k:?}");
    }

    #[test]
    fn gap_leaves_are_marked_gap_and_synthetic() {
        // Every leaf produced by `gap_leaf` is a gap: `gap=true`
        // and `synthetic=true`, not just license headers. Real
        // sections stay `gap=false` (Round A model fix).
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        let src = "$x = 1\n$y = 2\n\nfunction Get-Thing {\n    return $x\n}\n";
        let o = outline_profile(src, &profile, &opts("powershell"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let code = flat.iter().find(|s| s.kind == "code" && s.start_line == 1).expect("code gap leaf");
        assert_eq!((code.start_line, code.end_line), (1, 2));
        assert!(code.gap, "code gap leaf must have gap=true");
        assert!(code.synthetic, "code gap leaf must have synthetic=true");
        let f = flat.iter().find(|s| s.kind == "fn").expect("fn section");
        assert!(!f.gap, "real fn must have gap=false");
        assert!(!f.synthetic, "real fn must have synthetic=false");
    }

    #[test]
    fn gap_leaf_lists_one_member_per_line() {
        // Round C: a gap leaf records one member per
        // declaration-like line in its run, so the grouped lines
        // are recoverable.
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        let src = "$x = 1\n$y = 2\n\nfunction Get-Thing {\n    return $x\n}\n";
        let o = outline_profile(src, &profile, &opts("powershell"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let code = flat.iter().find(|s| s.kind == "code" && s.start_line == 1).expect("code gap leaf");
        assert_eq!((code.start_line, code.end_line), (1, 2));
        assert_eq!(code.members.len(), 2);
        assert_eq!(code.members[0].line, 1);
        assert_eq!(code.members[0].text, "$x = 1");
        assert_eq!(code.members[0].kind, "code");
        assert_eq!(code.members[1].line, 2);
        assert_eq!(code.members[1].text, "$y = 2");
    }

    #[test]
    fn kotlin_fun_with_nested_generics_is_section() {
        // A `fun` whose type-parameter list itself contains a
        // generic (`Comparable<T>` — one level of nesting) must
        // still match the profile instead of falling back to the
        // generic tier (Round A: nested-generics regex).
        let src = "fun <T : Comparable<T>> maxOf(a: T, b: T): T {\n    return if (a > b) a else b\n}\n";
        let o = outline_source(src, "kotlin");
        check_ok(&o, src);
        assert!(!o.fallback, "kotlin must not fall back to generic");
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let f = flat.iter().find(|s| s.kind == "fn").expect("fn section");
        assert!(f.description.contains("maxOf"), "fn name: {:?}", f.description);
        assert_eq!((f.start_line, f.end_line), (1, 3));
    }

    #[test]
    fn rust_impl_with_nested_generics_is_section() {
        // An `impl` whose type-parameter list itself contains a
        // generic (`Iterator<Item = String>` — one level of
        // nesting) must still match the profile (Round A:
        // nested-generics regex).
        let src = "impl<I: Iterator<Item = String>> Processor<I> {\n    fn run(&mut self) {}\n}\n";
        let o = outline_source(src, "rust");
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let imp = flat.iter().find(|s| s.kind == "impl").expect("impl section");
        assert!(imp.description.contains("Processor"), "impl name: {:?}", imp.description);
        assert_eq!((imp.start_line, imp.end_line), (1, 3));
    }

    #[test]
    fn clojure_ns_does_not_swallow_defns() {
        // Without `eof_scope`, the `ns` form ends at its own
        // closing paren and the `defn`s are top-level siblings,
        // not children swallowed by a whole-file `ns` range
        // (Round A: clojure namespace fix).
        let src = fixture("clojure", "sample.clj");
        let o = outline_source(&src, "clojure");
        check_ok(&o, &src);
        let ns = o.sections.iter().find(|s| s.kind == "namespace").expect("ns section");
        // Starts at L1: the two `;;` header comments fold into the
        // section (standard comment attachment); ends at L4, its own
        // closing paren — not at end of file.
        assert_eq!((ns.start_line, ns.end_line), (1, 4), "ns ends at its closing paren");
        assert!(
            !ns.children.iter().any(|c| c.kind == "fn"),
            "defns must not be children of ns: {:?}",
            ns.children.iter().map(|c| c.kind.clone()).collect::<Vec<_>>()
        );
        let top_fns: Vec<&Section> = o.sections.iter().filter(|s| s.kind == "fn").collect();
        assert_eq!(top_fns.len(), 2, "both defns are top-level");
        assert!(top_fns.iter().all(|s| s.start_line > ns.end_line));
    }

    #[test]
    fn powershell_foreach_object_scriptblock_is_section() {
        // A pipeline into `ForEach-Object { … }` (and its `%`
        // alias, plus the same-shaped `Where-Object` / `?`) is a
        // scriptblock section; a bare command name with no block
        // is not (Round A: powershell scriptblock declaration).
        let profile = embedded_profiles().for_lang("powershell").expect("powershell profile");
        for (src, want_kind) in [
            ("Get-ChildItem -Path . | ForEach-Object {\n    Write-Host $_.Name\n}\n", "foreach-object"),
            ("Get-ChildItem | % {\n    Write-Host $_.Name\n}\n", "foreach-object"),
            ("Get-ChildItem | Where-Object {\n    $_.Length -gt 0\n}\n", "where-object"),
            ("Get-ChildItem | ? {\n    $_.Length -gt 0\n}\n", "where-object"),
        ] {
            let o = outline_profile(src, &profile, &opts("powershell"));
            check_ok(&o, src);
            let mut flat = Vec::new();
            flatten(&o.sections, &mut flat);
            let sb = flat
                .iter()
                .find(|s| s.kind == want_kind)
                .unwrap_or_else(|| panic!("{want_kind} section missing for {src:?}: {:?}", flat.iter().map(|s| s.kind.clone()).collect::<Vec<_>>()));
            assert_eq!((sb.start_line, sb.end_line), (1, 3), "{src:?}");
        }
        // Bare command name with no block: no scriptblock section.
        let src = "Get-ChildItem | ForEach-Object -Process $handler\n";
        let o = outline_profile(src, &profile, &opts("powershell"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert!(
            flat.iter().all(|s| s.kind != "foreach-object"),
            "bare ForEach-Object without a block must not be a section"
        );
    }

    #[test]
    fn powershell_scriptblock_if_nests_at_depth_three() {
        // Round D task 5 (verify-holds): the asd.ps1 L296 `if`
        // is depth 3 — under its ForEach-Object scriptblock,
        // itself under the outer `if`. Tier-2 nesting is
        // range-containment, so the chain must hold.
        let src = "if ($targetPath) {\n    Get-ChildItem -Path $targetPath | ForEach-Object {\n        if ($_.Name -eq \"x\") {\n            Write-Host $_.Name\n        }\n    }\n}\n";
        let o = outline_source(src, "powershell");
        check_ok(&o, src);
        assert_eq!(o.sections.len(), 1, "one top-level if");
        let outer = &o.sections[0];
        assert_eq!(outer.kind, "if");
        assert_eq!((outer.start_line, outer.end_line), (1, 7));
        let sb = outer.children.iter().find(|s| s.kind == "foreach-object").expect("scriptblock child");
        assert_eq!((sb.start_line, sb.end_line), (2, 6));
        let inner = sb.children.iter().find(|s| s.kind == "if").expect("inner if at depth 3");
        assert_eq!((inner.start_line, inner.end_line), (3, 5));
    }

    #[test]
    fn kotlin_partition_body_under_partition() {
        // Round D (verify-holds): the QuickSort.kt `partition`
        // body (while/if with a blank line inside) stays inside
        // the `partition` fn — no body section leaks to top
        // level. The KDoc case is fixed via the Round A regex;
        // tier 3 does not own this path.
        let src = "fun partition(arr: IntArray, low: Int, high: Int): Int {\n    val pivot = arr[high]\n    var i = low - 1\n\n    var j = low\n    while (j < high) {\n        if (arr[j] < pivot) {\n            i++\n            swap(arr, i, j)\n        }\n        j++\n    }\n    swap(arr, i + 1, high)\n    return i + 1\n}\n";
        let o = outline_source(src, "kotlin");
        check_ok(&o, src);
        assert!(!o.fallback, "kotlin must not fall back to generic");
        assert_eq!(o.sections.len(), 1, "partition is the only top-level section");
        let f = &o.sections[0];
        assert_eq!(f.kind, "fn");
        assert!(f.description.contains("partition"), "fn name: {:?}", f.description);
        assert_eq!((f.start_line, f.end_line), (1, 15), "partition spans its whole body");
        assert!(f.children.is_empty(), "no control-flow child sections in the profile");
    }

    // -----------------------------------------------------------------
    // One test per shipped profile: fixture outlines, partition holds,
    // and a language-specific construct is captured.
    // -----------------------------------------------------------------

    /// (lang, fixture file, expected kinds present, description substring)
    const PER_PROFILE: &[(&str, &str, &[&str], &str)] = &[
        ("rust", "sample.rs", &["struct", "impl", "fn"], "fn main() {"),
        ("python", "sample.py", &["class", "fn"], "def main():"),
        ("javascript", "sample.js", &["class", "fn", "method"], "export class Parser {"),
        ("typescript", "sample.ts", &["interface", "enum", "class"], "export interface User {"),
        ("go", "sample.go", &["type", "fn"], "func NewParser(src string) *Parser {"),
        ("c", "sample.c", &["struct", "fn"], "int main(void) {"),
        ("cpp", "sample.cpp", &["namespace", "class", "fn"], "T doubled(T value) {"),
        ("java", "sample.java", &["class", "method"], "public String nextToken() {"),
        ("ruby", "sample.rb", &["class", "module", "fn"], "def next_token"),
        ("shell", "sample.sh", &["fn"], "new_parser() {"),
        ("perl", "sample.pl", &["package", "fn"], "sub greet {"),
        ("powershell", "sample.ps1", &["param", "fn", "switch", "case", "if"], "switch ($Name) {"),
        ("kotlin", "sample.kt", &["class", "fn"], "fun greet(): String {"),
        ("clojure", "sample.clj", &["namespace", "fn"], "(defn greet [name]"),
        ("julia", "sample.jl", &["module", "struct", "fn"], "function greet(p::Person)"),
        ("make", "Makefile", &["target", "var"], "build:"),
        ("dockerfile", "Dockerfile", &["instruction"], "RUN cargo fetch"),
        ("hcl", "sample.tf", &["block"], "resource \"aws_s3_bucket\" \"data\" {"),
        ("protobuf", "sample.proto", &["message", "service", "rpc"], "rpc Greet(GreetRequest)"),
    ];

    #[test]
    fn every_profile_outlines_its_fixture() {
        for (lang, file, want_kinds, want_desc) in PER_PROFILE {
            // The Makefile fixture dir is `fixtures/makefile/` (the
            // P1 name); every other dir matches the language id.
            let dir = if *lang == "make" { "makefile" } else { lang };
            let src = fixture(dir, file);
            let o = outline_source(&src, lang);
            assert_eq!(o.tier, Tier::Profile, "{lang}: expected tier profile");
            assert!(!o.fallback, "{lang}: fell back ({:?})", o.fallback_reason);
            {
                let lines = normalize_lines(&src);
                assert!(
                    verify_tree(&o.sections, lines.len(), &lines).is_ok(),
                    "{lang}: partition/range violation: {:?}",
                    verify_tree(&o.sections, lines.len(), &lines)
                );
            }
            let k = kinds(&o.sections);
            for want in *want_kinds {
                assert!(k.contains(&want.to_string()), "{lang}: kind '{want}' missing; got {k:?}");
            }
            let d = descs(&o.sections);
            assert!(
                d.iter().any(|x| x.contains(want_desc)),
                "{lang}: description containing '{want_desc}' missing; got {d:?}"
            );
        }
    }
}

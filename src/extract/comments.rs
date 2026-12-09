//! Module B: logical comment extraction.
//!
//! The extractor lexes source with a small language-profile state
//! machine so comment markers inside strings, template literals,
//! raw strings, and common heredoc forms are not treated as comments.
//! It returns every comment fragment, the standalone blocks formed
//! from those fragments, and *section candidates*: a titled standalone
//! block plus the following code it plausibly introduces.
//!
//! Two prototype behaviours are deliberately **not** reproduced:
//!
//! * `comment_scan.py` starts the first section at line 1, assigning
//!   all leading code to the first comment — even when that comment is
//!   indented inside a function. Here a candidate starts at its own
//!   comment; leading code is reported separately as unassociated.
//! * The prototype associates following code until the next marker or
//!   end of file regardless of scope. Here association also stops at
//!   a clear dedent to a non-closing code line after code has been
//!   associated, and the excluded code is reported as unassociated.
//!
//! The result exposes locations and candidates only. It does not
//! build a hybrid code/comment hierarchy.

use serde::Serialize;

use super::common::{LineRange, SourceInput};

// ------------------------------------------------------------------
// Public model
// ------------------------------------------------------------------

/// Classification of one source line, retained in the result so
/// Module C (comment statistics) can reuse this lexing instead of
/// scanning the file again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    /// No code and no comment content.
    Blank,
    /// Code (including string/heredoc content), no comment.
    Code,
    /// Comment content only.
    Comment,
    /// Both code and comment content (for example a trailing comment,
    /// or code following a block comment's closer).
    Mixed,
}

/// Per-line lexical classification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LineClassification {
    /// The line itself.
    pub range: LineRange,
    /// Blank / code / comment / mixed.
    pub kind: LineKind,
    /// The line contains code (or string/heredoc content).
    pub has_code: bool,
    /// The line contains comment content.
    pub has_comment: bool,
}

/// Where a comment fragment sits relative to code on its lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentPlacement {
    /// No code before it or after it on the lines it spans.
    Standalone,
    /// No code before it, but code follows on its closing line.
    Leading,
    /// Code precedes it on its opening line.
    Trailing,
    /// Code on both sides (only possible for block comments).
    Embedded,
}

/// A semantic role a comment can play. Roles are not exclusive: a
/// block can be both a file header and a license header, or both
/// declaration documentation and a section candidate's title.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentRole {
    /// Contains license/copyright terms.
    LicenseHeader,
    /// Sits at the top of the file and introduces it.
    FileHeader,
    /// Uses documentation-comment syntax or sits directly against a
    /// declaration it plausibly documents.
    DeclarationDocumentation,
    /// Titles a section candidate (a potential logical section).
    LogicalSectionMarker,
    /// A comment sharing a line with code.
    InlineExplanatory,
    /// Text that looks like disabled source code (heuristic).
    CommentedOutCode,
    /// No more specific role could be determined.
    Ordinary,
}

/// One comment occurrence: a line comment, or one block comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommentFragment {
    /// Lines spanned by the comment.
    pub range: LineRange,
    /// The opening marker, for example `//`, `#`, or `/*`.
    pub marker: String,
    /// True for a block comment (`/* ... */` and friends).
    pub block_comment: bool,
    /// Placement relative to code.
    pub placement: CommentPlacement,
    /// Exact source text of the comment, delimiters included. For a
    /// multi-line block this is the spanned source lines joined by
    /// `\n` (line endings are the normalized ones).
    pub raw_text: String,
    /// Comment content with delimiters and common decoration removed,
    /// one entry per source line.
    pub text_lines: Vec<String>,
    /// Semantic roles (never empty).
    pub roles: Vec<CommentRole>,
}

/// A standalone comment block: a run of consecutive standalone line
/// comments, or one self-contained block comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommentBlock {
    /// Lines spanned by the block.
    pub range: LineRange,
    /// True when the block is a single block comment.
    pub block_comment: bool,
    /// Indices into [`CommentExtraction::fragments`].
    pub fragments: Vec<usize>,
    /// Exact source lines spanned by the block, joined by `\n`.
    pub raw_text: String,
    /// Cleaned comment content, one entry per source line.
    pub text_lines: Vec<String>,
    /// Cleaned first-sentence title (the prototype's convention:
    /// first sentence, decoration stripped, capped at 80 chars), or
    /// `None` when the block carries no letter-bearing title (a
    /// separator-only or bare-number block).
    pub title: Option<String>,
    /// Visual indent width of the block's first line.
    pub indent: usize,
    /// Semantic roles (never empty).
    pub roles: Vec<CommentRole>,
}

/// A potential logical section: a titled standalone block plus the
/// code associated with it by proximity. This is a candidate, not a
/// claim about the file's final hybrid hierarchy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SectionCandidate {
    /// Title from the candidate's first header block.
    pub title: String,
    /// Index of the title block in [`CommentExtraction::blocks`].
    pub title_block: usize,
    /// All header blocks grouped into this candidate (consecutive
    /// titled blocks with no code between them group together,
    /// unless either is a block comment).
    pub header_blocks: Vec<usize>,
    /// Lines spanned by the grouped header blocks.
    pub header_range: LineRange,
    /// The candidate's full associated range: from its first header
    /// block through its associated following code.
    pub range: LineRange,
    /// The following-code part of `range`, if any code is associated.
    pub following_code_range: Option<LineRange>,
    /// Visual indent of the title line — an indentation signal for
    /// callers, not a hierarchy decision.
    pub indent: usize,
    /// True when the title block carries an explicit structured
    /// marker signal (`#region`, a numbered label, a framed title,
    /// a MATLAB `%%`, ...).
    pub structured: bool,
}

/// Complete Module B result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommentExtraction {
    /// Canonical language id used, when known.
    pub language: Option<String>,
    /// False when no comment syntax is known for the language/path.
    pub supported: bool,
    /// Total normalized lines.
    pub total_lines: usize,
    /// Per-line classifications, in line order (Module C's input).
    pub lines: Vec<LineClassification>,
    /// Every comment fragment, in source order.
    pub fragments: Vec<CommentFragment>,
    /// Standalone blocks formed from the fragments.
    pub blocks: Vec<CommentBlock>,
    /// Section candidates, in source order.
    pub section_candidates: Vec<SectionCandidate>,
    /// Code before the first candidate, if any. Never attributed to
    /// the first candidate.
    pub leading_code_range: Option<LineRange>,
    /// Code-containing spans not associated with any candidate
    /// (including the leading span, when candidates exist).
    pub unassociated_code_ranges: Vec<LineRange>,
}

// ------------------------------------------------------------------
// Language syntax profiles
// ------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LexProfile {
    Python,
    Shell,
    PowerShell,
    Ruby,
    HashStrings,
    GenericHash,
    Julia,
    Rust,
    Go,
    JavaScript,
    C,
    JavaLike,
    Php,
    Haskell,
    Lua,
    Sql,
    Css,
    Html,
    Percent,
    Matlab,
    Semicolon,
}

#[derive(Debug, Clone, Copy)]
struct Syntax {
    line_markers: &'static [&'static str],
    /// Block pairs, longest opening marker first.
    block_pairs: &'static [(&'static str, &'static str)],
    nested_blocks: bool,
    profile: LexProfile,
}

const C_SYNTAX: Syntax = Syntax {
    line_markers: &["//"],
    block_pairs: &[("/*", "*/")],
    nested_blocks: false,
    profile: LexProfile::C,
};

fn syntax_for(input: &SourceInput<'_>) -> Option<(String, Syntax)> {
    let mut language = input.language.map(canonical_language);
    if language.is_none() {
        if let Some(path) = input.path {
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                language = language_for_extension(&ext.to_lowercase());
            }
        }
    }
    let language = language?;
    let syntax = match language.as_str() {
        "python" => Syntax { line_markers: &["#"], block_pairs: &[], nested_blocks: false, profile: LexProfile::Python },
        "shell" => Syntax { line_markers: &["#"], block_pairs: &[], nested_blocks: false, profile: LexProfile::Shell },
        "powershell" => Syntax {
            line_markers: &["#"],
            block_pairs: &[("<#", "#>")],
            nested_blocks: false,
            profile: LexProfile::PowerShell,
        },
        "ruby" => Syntax {
            line_markers: &["#"],
            block_pairs: &[("=begin", "=end")],
            nested_blocks: false,
            profile: LexProfile::Ruby,
        },
        "perl" => Syntax { line_markers: &["#"], block_pairs: &[], nested_blocks: false, profile: LexProfile::Ruby },
        "r" | "yaml" | "toml" => Syntax {
            line_markers: &["#"],
            block_pairs: &[],
            nested_blocks: false,
            profile: LexProfile::HashStrings,
        },
        "make" | "cmake" | "dockerfile" | "ini" => Syntax {
            line_markers: &["#"],
            block_pairs: &[],
            nested_blocks: false,
            profile: LexProfile::GenericHash,
        },
        "julia" => Syntax {
            line_markers: &["#"],
            block_pairs: &[("#=", "=#")],
            nested_blocks: true,
            profile: LexProfile::Julia,
        },
        "rust" => Syntax { nested_blocks: true, profile: LexProfile::Rust, ..C_SYNTAX },
        "go" => Syntax { profile: LexProfile::Go, ..C_SYNTAX },
        "javascript" | "typescript" => Syntax { profile: LexProfile::JavaScript, ..C_SYNTAX },
        "c" | "cpp" => C_SYNTAX,
        "java" | "csharp" | "dart" => Syntax { profile: LexProfile::JavaLike, ..C_SYNTAX },
        "kotlin" | "swift" | "scala" => {
            Syntax { nested_blocks: true, profile: LexProfile::JavaLike, ..C_SYNTAX }
        }
        "php" => Syntax {
            line_markers: &["//", "#"],
            block_pairs: &[("/*", "*/")],
            nested_blocks: false,
            profile: LexProfile::Php,
        },
        "haskell" => Syntax {
            line_markers: &["--"],
            block_pairs: &[("{-", "-}")],
            nested_blocks: true,
            profile: LexProfile::Haskell,
        },
        "lua" => Syntax {
            line_markers: &["--"],
            block_pairs: &[("--[[", "]]")],
            nested_blocks: false,
            profile: LexProfile::Lua,
        },
        "sql" => Syntax { line_markers: &["--"], block_pairs: &[], nested_blocks: false, profile: LexProfile::Sql },
        "css" => Syntax {
            line_markers: &[],
            block_pairs: &[("/*", "*/")],
            nested_blocks: false,
            profile: LexProfile::Css,
        },
        // Language-id adapter (added when this module was
        // ported into the main library line): `scss` and
        // `less` are their own detection ids there (split
        // out of `css` when the tree-sitter CSS grammar
        // landed), and both languages have `//` line
        // comments plus `/* */` blocks — the C marker set,
        // lexed with the JavaScript string profile, the
        // closest fit. Plain `css` keeps its block-only
        // profile above: CSS itself has no `//` comments.
        "scss" | "less" => Syntax { profile: LexProfile::JavaScript, ..C_SYNTAX },
        "html" | "xml" => Syntax {
            line_markers: &[],
            block_pairs: &[("<!--", "-->")],
            nested_blocks: false,
            profile: LexProfile::Html,
        },
        "tex" => Syntax { line_markers: &["%"], block_pairs: &[], nested_blocks: false, profile: LexProfile::Percent },
        "matlab" => Syntax {
            line_markers: &["%"],
            block_pairs: &[("%{", "%}")],
            nested_blocks: false,
            profile: LexProfile::Matlab,
        },
        "m" => Syntax {
            line_markers: &["//", "%"],
            block_pairs: &[("/*", "*/"), ("%{", "%}")],
            nested_blocks: false,
            profile: LexProfile::Matlab,
        },
        "clojure" | "lisp" | "elisp" | "scheme" => Syntax {
            line_markers: &[";"],
            block_pairs: &[],
            nested_blocks: false,
            profile: LexProfile::Semicolon,
        },
        _ => return None,
    };
    Some((language, syntax))
}

fn canonical_language(name: &str) -> String {
    let n = name.trim().to_lowercase();
    match n.as_str() {
        "c++" => "cpp".to_string(),
        "c#" => "csharp".to_string(),
        "golang" => "go".to_string(),
        "js" => "javascript".to_string(),
        "ts" => "typescript".to_string(),
        // Language-id adapter (see the `scss`/`less` arm in
        // `syntax_for`): the main library line detects `.tsx`
        // as its own id, where this module was written when
        // tsx collapsed into typescript. TSX comment syntax
        // is TypeScript's (`//` and `/* */`), so the id
        // canonicalizes to `typescript` here.
        "tsx" => "typescript".to_string(),
        "objective-c" | "objc" => "m".to_string(),
        "latex" => "tex".to_string(),
        "sh" | "bash" | "zsh" => "shell".to_string(),
        "ps1" => "powershell".to_string(),
        "py" => "python".to_string(),
        _ => n,
    }
}

fn language_for_extension(ext: &str) -> Option<String> {
    let language = match ext {
        "py" | "pyi" => "python",
        "sh" | "bash" | "zsh" => "shell",
        "ps1" | "psm1" | "psd1" => "powershell",
        "rb" => "ruby",
        "pl" | "pm" => "perl",
        "r" => "r",
        "jl" => "julia",
        "hs" => "haskell",
        "sql" => "sql",
        "css" => "css",
        "scss" => "scss",
        "less" => "less",
        "tex" => "tex",
        "m" => "m",
        "lua" => "lua",
        "clj" | "cljs" => "clojure",
        "html" | "htm" => "html",
        "xml" => "xml",
        "rs" => "rust",
        "go" => "go",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "mts" | "cts" | "tsx" => "typescript",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hxx" => "cpp",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "swift" => "swift",
        "scala" | "sc" => "scala",
        "cs" => "csharp",
        "dart" => "dart",
        "php" => "php",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "cmake" => "cmake",
        _ => return None,
    };
    Some(language.to_string())
}

// ------------------------------------------------------------------
// Lexer
// ------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Escape {
    Backslash,
    Backtick,
    DoubleUp,
    None,
}

#[derive(Debug, Clone)]
enum StrKind {
    Single(Escape),
    Double(Escape),
    TripleSingle,
    TripleDouble,
    Backtick,
    Template,
    RawRust(usize),
    LongBracket(String),
    CharLiteral,
}

impl StrKind {
    fn line_bound(&self) -> bool {
        matches!(self, StrKind::Single(_) | StrKind::Double(_) | StrKind::CharLiteral)
    }
}

enum Frame {
    Block { end: &'static str, start: String, depth: usize, frag: usize },
    Str(StrKind),
    TemplateExpr { braces: usize },
    Heredoc { delimiter: String },
    HereString { end: &'static str },
}

#[derive(Debug, Clone)]
struct FragBuild {
    start_line: usize,
    marker: String,
    block: bool,
    code_before: bool,
    code_after: bool,
    /// (line index, start char, end char) per spanned line.
    raw_segments: Vec<(usize, usize, usize)>,
    /// Same shape, delimiters excluded.
    content_segments: Vec<(usize, usize, usize)>,
}

struct Lexed {
    lines_text: Vec<String>,
    /// (has_code, has_comment) per line.
    line_info: Vec<(bool, bool)>,
    directive_lines: Vec<bool>,
    fragments: Vec<FragBuild>,
}

fn starts_at(ch: &[char], pos: usize, needle: &str) -> bool {
    let needle: Vec<char> = needle.chars().collect();
    pos + needle.len() <= ch.len() && ch[pos..pos + needle.len()] == needle[..]
}

fn find_str(ch: &[char], from: usize, needle: &str) -> Option<usize> {
    let n = needle.chars().count();
    if n == 0 || from + n > ch.len() {
        return None;
    }
    (from..=ch.len() - n).find(|&i| starts_at(ch, i, needle))
}

fn slice(ch: &[char], start: usize, end: usize) -> String {
    ch[start.min(ch.len())..end.min(ch.len())].iter().collect()
}

fn note_code(
    line_info: &mut [(bool, bool)],
    fragments: &mut [FragBuild],
    just_closed: &mut Vec<usize>,
    line: usize,
) {
    line_info[line].0 = true;
    for idx in just_closed.drain(..) {
        fragments[idx].code_after = true;
    }
}

/// Scan a string body starting after its opening delimiter.
/// Returns (new position, closed, enter-template-expression).
fn scan_string(ch: &[char], mut pos: usize, kind: &StrKind) -> (usize, bool, bool) {
    let len = ch.len();
    match kind {
        StrKind::Single(esc) | StrKind::Double(esc) => {
            let delim = if matches!(kind, StrKind::Double(_)) { '"' } else { '\'' };
            scan_quoted(ch, pos, delim, *esc)
        }
        StrKind::CharLiteral => scan_quoted(ch, pos, '\'', Escape::Backslash),
        StrKind::TripleSingle | StrKind::TripleDouble => {
            let delim = if matches!(kind, StrKind::TripleSingle) { '\'' } else { '"' };
            while pos < len {
                if ch[pos] == '\\' {
                    pos += 2;
                    continue;
                }
                if ch[pos] == delim
                    && pos + 2 < len
                    && ch[pos + 1] == delim
                    && ch[pos + 2] == delim
                {
                    return (pos + 3, true, false);
                }
                pos += 1;
            }
            (len, false, false)
        }
        StrKind::Backtick => match find_str(ch, pos, "`") {
            Some(i) => (i + 1, true, false),
            None => (len, false, false),
        },
        StrKind::Template => {
            while pos < len {
                if ch[pos] == '\\' {
                    pos += 2;
                    continue;
                }
                if ch[pos] == '`' {
                    return (pos + 1, true, false);
                }
                if ch[pos] == '$' && pos + 1 < len && ch[pos + 1] == '{' {
                    return (pos + 2, false, true);
                }
                pos += 1;
            }
            (len, false, false)
        }
        StrKind::RawRust(hashes) => {
            let mut i = pos;
            while i < len {
                if ch[i] == '"' {
                    let mut count = 0;
                    while i + 1 + count < len && ch[i + 1 + count] == '#' {
                        count += 1;
                    }
                    if count == *hashes {
                        return (i + 1 + count, true, false);
                    }
                }
                i += 1;
            }
            (len, false, false)
        }
        StrKind::LongBracket(end) => match find_str(ch, pos, end) {
            Some(i) => (i + end.chars().count(), true, false),
            None => (len, false, false),
        },
    }
}

fn scan_quoted(ch: &[char], mut pos: usize, delim: char, esc: Escape) -> (usize, bool, bool) {
    let len = ch.len();
    while pos < len {
        match esc {
            Escape::Backslash if ch[pos] == '\\' => pos += 2,
            Escape::Backtick if ch[pos] == '`' => pos += 2,
            Escape::DoubleUp if ch[pos] == delim && pos + 1 < len && ch[pos + 1] == delim => {
                pos += 2
            }
            _ if ch[pos] == delim => return (pos + 1, true, false),
            _ => pos += 1,
        }
    }
    (len, false, false)
}

fn simple_char_literal(ch: &[char], pos: usize) -> bool {
    (pos + 1 < ch.len() && ch[pos + 1] == '\\')
        || (pos + 2 < ch.len() && ch[pos + 2] == '\'')
}

/// Detect a string opening at `pos`. Returns the kind and the number
/// of chars the opening delimiter occupies.
fn string_start(
    profile: LexProfile,
    ch: &[char],
    pos: usize,
    prev_sig: Option<char>,
) -> Option<(StrKind, usize)> {
    let c = ch[pos];
    let triple = |q: char| pos + 2 < ch.len() && ch[pos + 1] == q && ch[pos + 2] == q;
    match profile {
        LexProfile::Python => {
            // A trailing r/R in the identifier directly before the
            // quote marks a raw string.
            let mut j = pos;
            let mut raw = false;
            while j > 0 && (ch[j - 1].is_ascii_alphanumeric() || ch[j - 1] == '_') {
                j -= 1;
                if ch[j] == 'r' || ch[j] == 'R' {
                    raw = true;
                }
            }
            let esc = if raw { Escape::None } else { Escape::Backslash };
            match c {
                '\'' if triple('\'') => Some((StrKind::TripleSingle, 3)),
                '\'' => Some((StrKind::Single(esc), 1)),
                '"' if triple('"') => Some((StrKind::TripleDouble, 3)),
                '"' => Some((StrKind::Double(esc), 1)),
                _ => None,
            }
        }
        LexProfile::Shell => match c {
            '\'' => Some((StrKind::Single(Escape::None), 1)),
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            _ => None,
        },
        LexProfile::PowerShell => match c {
            '\'' => Some((StrKind::Single(Escape::DoubleUp), 1)),
            '"' => Some((StrKind::Double(Escape::Backtick), 1)),
            _ => None,
        },
        LexProfile::Ruby | LexProfile::HashStrings => match c {
            '\'' => Some((StrKind::Single(Escape::Backslash), 1)),
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            _ => None,
        },
        LexProfile::GenericHash | LexProfile::Percent | LexProfile::Html => None,
        LexProfile::Julia | LexProfile::Haskell => match c {
            '"' if triple('"') => Some((StrKind::TripleDouble, 3)),
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            '\'' if simple_char_literal(ch, pos) => Some((StrKind::CharLiteral, 1)),
            _ => None,
        },
        LexProfile::Rust => {
            if c == 'r' {
                let mut j = pos + 1;
                let mut hashes = 0;
                while j < ch.len() && ch[j] == '#' {
                    hashes += 1;
                    j += 1;
                }
                if j < ch.len() && ch[j] == '"' {
                    return Some((StrKind::RawRust(hashes), j - pos + 1));
                }
                return None;
            }
            match c {
                '"' => Some((StrKind::Double(Escape::Backslash), 1)),
                '\'' if simple_char_literal(ch, pos) => Some((StrKind::CharLiteral, 1)),
                _ => None,
            }
        }
        LexProfile::Go => match c {
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            '`' => Some((StrKind::Backtick, 1)),
            '\'' => Some((StrKind::Single(Escape::Backslash), 1)),
            _ => None,
        },
        LexProfile::JavaScript => match c {
            '\'' => Some((StrKind::Single(Escape::Backslash), 1)),
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            '`' => Some((StrKind::Template, 1)),
            _ => None,
        },
        LexProfile::C => match c {
            '\'' => Some((StrKind::Single(Escape::Backslash), 1)),
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            _ => None,
        },
        LexProfile::JavaLike => match c {
            '"' if triple('"') => Some((StrKind::TripleDouble, 3)),
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            '\'' => Some((StrKind::Single(Escape::Backslash), 1)),
            _ => None,
        },
        LexProfile::Php => match c {
            '\'' => Some((StrKind::Single(Escape::Backslash), 1)),
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            _ => None,
        },
        LexProfile::Lua => match c {
            '\'' => Some((StrKind::Single(Escape::Backslash), 1)),
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            '[' => {
                let mut j = pos + 1;
                let mut eq = 0;
                while j < ch.len() && ch[j] == '=' {
                    eq += 1;
                    j += 1;
                }
                if j < ch.len() && ch[j] == '[' && (eq > 0 || pos + 1 < ch.len()) {
                    let end = format!("]{}]", "=".repeat(eq));
                    Some((StrKind::LongBracket(end), j - pos + 1))
                } else {
                    None
                }
            }
            _ => None,
        },
        LexProfile::Sql => match c {
            '\'' => Some((StrKind::Single(Escape::DoubleUp), 1)),
            '"' => Some((StrKind::Double(Escape::DoubleUp), 1)),
            _ => None,
        },
        LexProfile::Css => match c {
            '\'' => Some((StrKind::Single(Escape::Backslash), 1)),
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            _ => None,
        },
        LexProfile::Matlab => match c {
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            '\'' => {
                let transpose = matches!(prev_sig, Some(p) if p.is_alphanumeric() || matches!(p, ')' | ']' | '}' | '.'));
                if transpose {
                    None
                } else {
                    Some((StrKind::Single(Escape::DoubleUp), 1))
                }
            }
            _ => None,
        },
        LexProfile::Semicolon => match c {
            '"' => Some((StrKind::Double(Escape::Backslash), 1)),
            _ => None,
        },
    }
}

fn parse_heredoc_delimiter(ch: &[char], pos: usize, php: bool) -> Option<String> {
    let mut j = pos + if php && starts_at(ch, pos, "<<<") { 3 } else { 2 };
    while j < ch.len() && (ch[j] == '-' || ch[j] == '~') {
        j += 1;
    }
    while j < ch.len() && (ch[j] == ' ' || ch[j] == '\t') {
        j += 1;
    }
    if j < ch.len() && (ch[j] == '\'' || ch[j] == '"') {
        j += 1;
    }
    let start = j;
    while j < ch.len() && (ch[j].is_ascii_alphanumeric() || ch[j] == '_') {
        j += 1;
    }
    if j > start && (ch[start].is_ascii_alphabetic() || ch[start] == '_') {
        Some(slice(ch, start, j))
    } else {
        None
    }
}

fn lex(input: &SourceInput<'_>, syntax: &Syntax) -> Lexed {
    let lines_text = input.lines();
    let n = lines_text.len();
    let mut line_info = vec![(false, false); n];
    let mut directive_lines = vec![false; n];
    let mut fragments: Vec<FragBuild> = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    let mut pending_heredocs: Vec<String> = Vec::new();
    let mut pending_here_string: Option<&'static str> = None;

    for li in 0..n {
        let line = &lines_text[li];
        let ch: Vec<char> = line.chars().collect();
        let len = ch.len();
        let mut pos = 0usize;
        let mut just_closed: Vec<usize> = Vec::new();
        let mut prev_sig: Option<char> = None;

        // A heredoc queued by a previous line consumes this line.
        if stack.is_empty() && !pending_heredocs.is_empty() {
            stack.push(Frame::Heredoc { delimiter: pending_heredocs.remove(0) });
        }
        if let Some(Frame::Heredoc { delimiter }) = stack.last() {
            line_info[li].0 = true;
            if line.trim() == delimiter.as_str() {
                stack.pop();
            }
            continue;
        }
        // A PowerShell here-string queued by a previous line.
        if stack.is_empty() && pending_here_string.is_some() {
            stack.push(Frame::HereString { end: pending_here_string.take().unwrap() });
        }
        if let Some(Frame::HereString { end }) = stack.last() {
            let end = *end;
            line_info[li].0 = true;
            let lead = line.chars().take_while(|c| *c == ' ' || *c == '\t').count();
            if starts_at(&ch, lead, end) {
                stack.pop();
                pos = lead + end.chars().count();
            } else {
                continue;
            }
        }

        // State carried into the line.
        match stack.last() {
            Some(Frame::Block { .. }) => line_info[li].1 = true,
            Some(Frame::Str(_)) => line_info[li].0 = true,
            _ => {}
        }

        // Shebang: code, never a comment.
        if li == 0 && line.starts_with("#!") {
            line_info[li].0 = true;
            continue;
        }
        // `#endregion` is a directive, not a comment.
        if syntax.line_markers.contains(&"#")
            && line
                .trim_start()
                .to_lowercase()
                .starts_with("#endregion")
        {
            line_info[li].0 = true;
            directive_lines[li] = true;
            continue;
        }

        while pos < len {
            // ---- block comment continuation ----
            if let Some(Frame::Block { end, start, depth, frag }) = stack.last() {
                let (end, start, mut depth, frag) = (*end, start.clone(), *depth, *frag);
                line_info[li].1 = true;
                let mut j = pos;
                let mut closed_at = None;
                while j < len {
                    if syntax.nested_blocks && starts_at(&ch, j, &start) {
                        depth += 1;
                        j += start.chars().count();
                        continue;
                    }
                    if starts_at(&ch, j, end) {
                        depth -= 1;
                        if depth == 0 {
                            closed_at = Some(j);
                            break;
                        }
                        j += end.chars().count();
                        continue;
                    }
                    j += 1;
                }
                match closed_at {
                    Some(close) => {
                        let end_len = end.chars().count();
                        fragments[frag].raw_segments.push((li, 0, close + end_len));
                        fragments[frag].content_segments.push((li, 0, close));
                        stack.pop();
                        just_closed.push(frag);
                        pos = close + end_len;
                        prev_sig = None;
                    }
                    None => {
                        fragments[frag].raw_segments.push((li, 0, len));
                        fragments[frag].content_segments.push((li, 0, len));
                        if let Some(Frame::Block { depth: d, .. }) = stack.last_mut() {
                            *d = depth;
                        }
                        pos = len;
                    }
                }
                continue;
            }
            // ---- string continuation ----
            if let Some(Frame::Str(kind)) = stack.last() {
                let kind = kind.clone();
                line_info[li].0 = true;
                let (new_pos, closed, enter_expr) = scan_string(&ch, pos, &kind);
                pos = new_pos;
                if enter_expr {
                    stack.push(Frame::TemplateExpr { braces: 0 });
                } else if closed {
                    stack.pop();
                    prev_sig = Some('"');
                }
                continue;
            }

            // ---- code context (also inside a template expression) ----
            let c = ch[pos];
            if c == ' ' || c == '\t' {
                pos += 1;
                continue;
            }
            if let Some(Frame::TemplateExpr { braces }) = stack.last_mut() {
                if c == '{' {
                    *braces += 1;
                    note_code(&mut line_info, &mut fragments, &mut just_closed, li);
                    prev_sig = Some(c);
                    pos += 1;
                    continue;
                }
                if c == '}' {
                    let close_template = *braces == 0;
                    if !close_template {
                        *braces -= 1;
                    }
                    note_code(&mut line_info, &mut fragments, &mut just_closed, li);
                    prev_sig = Some(c);
                    pos += 1;
                    if close_template {
                        stack.pop();
                    }
                    continue;
                }
            }

            // Block comment opening (longest markers are listed first
            // in each profile's table).
            let mut block_open: Option<(&'static str, &'static str)> = None;
            for &(start, end) in syntax.block_pairs {
                if start == "=begin" && pos != 0 {
                    continue;
                }
                if starts_at(&ch, pos, start) {
                    block_open = Some((start, end));
                    break;
                }
            }
            if let Some((start, end)) = block_open {
                line_info[li].1 = true;
                let start_len = start.chars().count();
                let end_len = end.chars().count();
                let idx = fragments.len();
                fragments.push(FragBuild {
                    start_line: li,
                    marker: start.to_string(),
                    block: true,
                    code_before: line_info[li].0,
                    code_after: false,
                    raw_segments: Vec::new(),
                    content_segments: Vec::new(),
                });
                if let Some(close) = find_str(&ch, pos + start_len, end) {
                    fragments[idx].raw_segments.push((li, pos, close + end_len));
                    fragments[idx].content_segments.push((li, pos + start_len, close));
                    just_closed.push(idx);
                    pos = close + end_len;
                } else {
                    fragments[idx].raw_segments.push((li, pos, len));
                    fragments[idx].content_segments.push((li, pos + start_len, len));
                    stack.push(Frame::Block { end, start: start.to_string(), depth: 1, frag: idx });
                    pos = len;
                }
                prev_sig = None;
                continue;
            }

            // Line comment opening.
            let mut line_marker: Option<&'static str> = None;
            for &marker in syntax.line_markers {
                if !starts_at(&ch, pos, marker) {
                    continue;
                }
                if marker == "#"
                    && matches!(syntax.profile, LexProfile::Shell | LexProfile::PowerShell)
                {
                    let ok = pos == 0
                        || matches!(ch[pos - 1], ' ' | '\t' | ';' | '|' | '&' | '(' | ')' | '{' | '}');
                    if !ok {
                        continue;
                    }
                }
                line_marker = Some(marker);
                break;
            }
            if let Some(marker) = line_marker {
                line_info[li].1 = true;
                fragments.push(FragBuild {
                    start_line: li,
                    marker: marker.to_string(),
                    block: false,
                    code_before: line_info[li].0,
                    code_after: false,
                    raw_segments: vec![(li, pos, len)],
                    content_segments: vec![(li, pos + marker.chars().count(), len)],
                });
                pos = len;
                prev_sig = None;
                continue;
            }

            // PowerShell here-string opening (must end the line).
            if syntax.profile == LexProfile::PowerShell
                && (starts_at(&ch, pos, "@\"") || starts_at(&ch, pos, "@'"))
                && ch[pos + 2..].iter().all(|c| *c == ' ' || *c == '\t')
            {
                note_code(&mut line_info, &mut fragments, &mut just_closed, li);
                pending_here_string = Some(if ch[pos + 1] == '"' { "\"@" } else { "'@" });
                pos = len;
                continue;
            }

            // Heredoc operator (shell / Ruby / Perl / PHP).
            if matches!(syntax.profile, LexProfile::Shell | LexProfile::Ruby | LexProfile::Php)
                && starts_at(&ch, pos, "<<")
            {
                if let Some(delim) =
                    parse_heredoc_delimiter(&ch, pos, syntax.profile == LexProfile::Php)
                {
                    pending_heredocs.push(delim);
                }
                note_code(&mut line_info, &mut fragments, &mut just_closed, li);
                prev_sig = Some('<');
                pos += 2;
                continue;
            }

            // String opening.
            if let Some((kind, consumed)) = string_start(syntax.profile, &ch, pos, prev_sig) {
                note_code(&mut line_info, &mut fragments, &mut just_closed, li);
                stack.push(Frame::Str(kind));
                pos += consumed;
                continue;
            }

            // Ordinary code char.
            note_code(&mut line_info, &mut fragments, &mut just_closed, li);
            prev_sig = Some(c);
            pos += 1;
        }

        // An unterminated line-bound string recovers at end of line.
        if let Some(Frame::Str(kind)) = stack.last() {
            if kind.line_bound() {
                stack.pop();
            }
        }
    }

    Lexed { lines_text, line_info, directive_lines, fragments }
}

// ------------------------------------------------------------------
// Titles (ported conventions from the prototype)
// ------------------------------------------------------------------

const TITLE_MAX_CHARS: usize = 80;
const ABBREVIATIONS: &[&str] = &[
    "mr", "mrs", "ms", "dr", "st", "vs", "etc", "fig", "no", "e.g", "i.e",
];

fn is_numeric_label(word: &str) -> bool {
    // `1`, `1.1`, `0.2`, or a token ending in a short dotted number
    // after a separator (`T1|0.2`). A four-digit year is not a label.
    let dotted = |s: &str| {
        let parts: Vec<&str> = s.split('.').collect();
        parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()))
            && !s.is_empty()
    };
    if dotted(word) {
        return true;
    }
    if let Some(idx) = word.rfind(|c: char| !c.is_ascii_alphanumeric()) {
        let tail = &word[idx + 1..];
        return tail.contains('.') && dotted(tail);
    }
    false
}

/// First sentence of `text`, honouring the prototype's exceptions:
/// abbreviations and short numeric labels do not end a sentence.
pub fn first_sentence(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '.' || c == '!' || c == '?' {
            // Terminator must be followed by whitespace + uppercase,
            // or by optional whitespace + end of text.
            let mut j = i + 1;
            let mut spaces = 0;
            while j < chars.len() && chars[j].is_whitespace() {
                spaces += 1;
                j += 1;
            }
            let boundary = j >= chars.len() || (spaces > 0 && chars[j].is_uppercase());
            if boundary {
                let before: String = chars[..i].iter().collect();
                let word = before.split_whitespace().last().unwrap_or("");
                if c == '.' && is_numeric_label(word) {
                    i += 1;
                    continue;
                }
                if ABBREVIATIONS.contains(&word.to_lowercase().trim_end_matches('.')) {
                    i += 1;
                    continue;
                }
                return chars[..=i].iter().collect::<String>().trim().to_string();
            }
        }
        i += 1;
    }
    text.trim().to_string()
}

fn truncate_title(title: &str) -> String {
    let chars: Vec<char> = title.chars().collect();
    if chars.len() <= TITLE_MAX_CHARS {
        return title.to_string();
    }
    let mut cut: String = chars[..TITLE_MAX_CHARS - 3].iter().collect();
    let cut_len = cut.chars().count();
    let next = chars.get(cut_len).copied();
    if !matches!(next, Some(' ' | '\t')) && cut.contains(' ') {
        if let Some(at) = cut.rfind(' ') {
            cut.truncate(at);
        }
    }
    format!("{}...", cut.trim_end())
}

/// The prototype's title cleaning: first sentence, decoration
/// (`-`, `=`, `*`, `_`) stripped from the ends, capped at 80 chars.
pub fn clean_title(text: &str) -> String {
    let sentence = first_sentence(text);
    let stripped = sentence.trim().trim_matches(['-', '=', '*', '_']).trim();
    truncate_title(stripped)
}

fn title_from_text_lines(text_lines: &[String]) -> Option<String> {
    let joined = text_lines
        .iter()
        .filter(|line| line.chars().any(|c| c.is_alphanumeric()))
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(" ");
    let title = clean_title(&joined);
    if title.chars().any(|c| c.is_alphabetic()) {
        Some(title)
    } else {
        None
    }
}

/// Clean the content of one line comment (the prototype's
/// `_strip_line_text` rules).
fn clean_line_text(raw: &str, marker: &str) -> String {
    let stripped = raw.trim_start();
    let text = match marker {
        "#" => {
            let lower = stripped.to_lowercase();
            if lower.starts_with("#region") {
                stripped["#region".len()..].to_string()
            } else {
                stripped.trim_start_matches('#').to_string()
            }
        }
        "//" => {
            if stripped.starts_with("///") || stripped.starts_with("//!") {
                stripped[3..].to_string()
            } else {
                stripped[2..].to_string()
            }
        }
        "--" => stripped[2..].to_string(),
        "%" => stripped.trim_start_matches('%').to_string(),
        ";" => stripped.trim_start_matches(';').to_string(),
        _ => stripped[marker.len()..].to_string(),
    };
    text.trim().to_string()
}

/// Clean one content line of a block comment.
fn clean_block_line(text: &str, strip_star: bool) -> String {
    let mut t = text.trim();
    if strip_star && t.starts_with('*') {
        t = t[1..].trim();
    }
    t.to_string()
}

// ------------------------------------------------------------------
// Classification helpers
// ------------------------------------------------------------------

fn looks_like_code(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    // Prose sentences are not code.
    if t.ends_with('.') && t.split_whitespace().count() >= 4 {
        return false;
    }
    if t.ends_with(';') || t == "{" || t == "}" || t.ends_with("};") {
        return true;
    }
    const KEYWORDS: &[&str] = &[
        "fn ", "func ", "def ", "class ", "struct ", "enum ", "trait ", "impl ", "interface ",
        "if ", "if(", "for ", "for(", "while ", "while(", "loop ", "match ", "switch ", "return ",
        "break", "continue", "import ", "from ", "use ", "package ", "const ", "static ", "let ",
        "var ", "val ", "function ", "sub ", "end", "begin",
    ];
    if KEYWORDS.iter().any(|k| t.starts_with(k))
        && t.chars().any(|c| matches!(c, '(' | '=' | '{' | ';' | ':'))
    {
        return true;
    }
    // Assignment: `name = ...` (but not `==`).
    let bytes: Vec<char> = t.chars().collect();
    for i in 1..bytes.len().saturating_sub(1) {
        if bytes[i] == '='
            && bytes[i + 1] != '='
            && bytes[i - 1] != '='
            && bytes[i - 1] != '!'
            && bytes[i - 1] != '<'
            && bytes[i - 1] != '>'
        {
            let lhs = &t[..t.char_indices().nth(i).map(|(b, _)| b).unwrap_or(0)];
            if !lhs.trim().is_empty()
                && lhs.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '[' | ']' | ' '))
                && !lhs.contains(" is ")
                && !lhs.contains(" are ")
            {
                return true;
            }
        }
    }
    // Bare call: `name(args)` with no space before the paren.
    if t.ends_with(')') || t.ends_with(");") {
        if let Some(open) = t.find('(') {
            let name = &t[..open];
            if !name.is_empty()
                && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '$'))
            {
                return true;
            }
        }
    }
    false
}

fn is_declaration_line(line: &str) -> bool {
    let t = line.trim_start();
    const STARTS: &[&str] = &[
        "fn ", "func ", "def ", "class ", "struct ", "enum ", "trait ", "impl ", "interface ",
        "type ", "pub ", "public ", "private ", "protected ", "static ", "async ", "function ",
        "sub ", "module ", "package ", "import ", "use ", "const ", "let ", "var ", "local ",
        "func(", "def(", "sealed ", "abstract ",
    ];
    STARTS.iter().any(|s| t.starts_with(s))
}

fn is_license_text(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "copyright",
        "spdx-license-identifier",
        "licensed under",
        "licence",
        "license",
        "permission is hereby granted",
        "gnu general public",
        "apache license",
        "mit license",
        "redistribution and use",
        "warranty",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn is_structured_title(raw_first_line: &str, title: &str, marker: &str) -> bool {
    if raw_first_line.to_lowercase().contains("#region") {
        return true;
    }
    if marker == "%" && raw_first_line.trim_start().starts_with("%%") {
        return true;
    }
    // Framed title: a run of --- or === decoration on the raw line.
    if raw_first_line.contains("---") || raw_first_line.contains("===") {
        return true;
    }
    // Numbered label: `1.`, `1.1`, `0.2|` ...
    let mut chars = title.chars().peekable();
    let mut saw_digit = false;
    while let Some(c) = chars.peek() {
        if c.is_ascii_digit() || *c == '.' {
            saw_digit = saw_digit || c.is_ascii_digit();
            chars.next();
        } else {
            break;
        }
    }
    saw_digit && matches!(chars.peek(), Some('.' | '|' | ')' | ' '))
}

// ------------------------------------------------------------------
// Assembly
// ------------------------------------------------------------------

fn is_closing_line(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with('}')
        || t.starts_with(')')
        || t.starts_with(']')
        || t == "end"
        || t.starts_with("end ")
        || t == "fi"
        || t == "done"
        || t == "esac"
}

/// Extract comment fragments, standalone blocks, and section
/// candidates from `input`. The language comes from
/// `input.language` when supplied, else from the extension of
/// `input.path`.
pub fn extract_comments(input: SourceInput<'_>) -> CommentExtraction {
    let lines_text = input.lines();
    let total_lines = lines_text.len();
    let (language, syntax) = match syntax_for(&input) {
        Some(pair) => pair,
        None => {
            let lines = lines_text
                .iter()
                .enumerate()
                .map(|(i, text)| {
                    let has_code = !text.trim().is_empty();
                    LineClassification {
                        range: LineRange::new(i + 1, i + 1),
                        kind: if has_code { LineKind::Code } else { LineKind::Blank },
                        has_code,
                        has_comment: false,
                    }
                })
                .collect();
            return CommentExtraction {
                language: input.language.map(|l| l.to_string()),
                supported: false,
                total_lines,
                lines,
                fragments: Vec::new(),
                blocks: Vec::new(),
                section_candidates: Vec::new(),
                leading_code_range: None,
                unassociated_code_ranges: Vec::new(),
            };
        }
    };

    let lexed = lex(&input, &syntax);
    let chars: Vec<Vec<char>> =
        lexed.lines_text.iter().map(|l| l.chars().collect()).collect();
    let frag_end: Vec<usize> =
        lexed.fragments.iter().map(|f| f.raw_segments.last().map(|s| s.0).unwrap_or(f.start_line)).collect();

    // ---- public fragments ----
    let mut fragments: Vec<CommentFragment> = Vec::with_capacity(lexed.fragments.len());
    for (fi, frag) in lexed.fragments.iter().enumerate() {
        let raw_text = frag
            .raw_segments
            .iter()
            .map(|&(li, a, b)| slice(&chars[li], a, b))
            .collect::<Vec<_>>()
            .join("\n");
        let text_lines: Vec<String> = if frag.block {
            frag.content_segments
                .iter()
                .map(|&(li, a, b)| clean_block_line(&slice(&chars[li], a, b), frag.marker == "/*"))
                .collect()
        } else {
            vec![clean_line_text(&raw_text, &frag.marker)]
        };
        let placement = match (frag.code_before, frag.code_after) {
            (false, false) => CommentPlacement::Standalone,
            (false, true) => CommentPlacement::Leading,
            (true, false) => CommentPlacement::Trailing,
            (true, true) => CommentPlacement::Embedded,
        };
        let mut roles = Vec::new();
        if frag.code_before {
            roles.push(CommentRole::InlineExplanatory);
        }
        if text_lines.iter().any(|line| looks_like_code(line)) {
            roles.push(CommentRole::CommentedOutCode);
        }
        if roles.is_empty() {
            roles.push(CommentRole::Ordinary);
        }
        fragments.push(CommentFragment {
            range: LineRange::new(frag.start_line + 1, frag_end[fi] + 1),
            marker: frag.marker.clone(),
            block_comment: frag.block,
            placement,
            raw_text,
            text_lines,
            roles,
        });
    }

    // ---- standalone blocks ----
    let mut blocks: Vec<CommentBlock> = Vec::new();
    let mut run: Vec<usize> = Vec::new();
    let flush_run = |blocks: &mut Vec<CommentBlock>, run: &mut Vec<usize>| {
        if !run.is_empty() {
            blocks.push(make_block(&lexed, &fragments, run.clone(), false));
            run.clear();
        }
    };
    for (fi, frag) in fragments.iter().enumerate() {
        if frag.block_comment {
            flush_run(&mut blocks, &mut run);
            if frag.placement == CommentPlacement::Standalone {
                blocks.push(make_block(&lexed, &fragments, vec![fi], true));
            }
        } else if frag.placement == CommentPlacement::Standalone {
            let consecutive = match run.last() {
                Some(&last) => frag.range.start == fragments[last].range.end + 1,
                None => false,
            };
            if !consecutive {
                flush_run(&mut blocks, &mut run);
            }
            run.push(fi);
        } else {
            flush_run(&mut blocks, &mut run);
        }
    }
    flush_run(&mut blocks, &mut run);

    // Block roles.
    for block in blocks.iter_mut() {
        let mut roles = Vec::new();
        let joined = block.text_lines.join("\n");
        if is_license_text(&joined) {
            roles.push(CommentRole::LicenseHeader);
        }
        if block.range.start <= 3 {
            roles.push(CommentRole::FileHeader);
        }
        let doc_syntax = block.fragments.iter().any(|&fi| {
            let raw = fragments[fi].raw_text.trim_start();
            raw.starts_with("///") || raw.starts_with("//!") || raw.starts_with("/**") || raw.starts_with("/*!")
        });
        let next = block.range.end; // 0-based index of the following line
        let doc_adjacent = next < total_lines
            && lexed.line_info[next].0
            && is_declaration_line(&lexed.lines_text[next]);
        if doc_syntax || doc_adjacent {
            roles.push(CommentRole::DeclarationDocumentation);
        }
        let nonempty = block.text_lines.iter().filter(|l| !l.trim().is_empty()).count();
        let code_lines = block.text_lines.iter().filter(|l| looks_like_code(l)).count();
        if code_lines > 0 && code_lines * 2 >= nonempty.max(1) {
            roles.push(CommentRole::CommentedOutCode);
        }
        if roles.is_empty() {
            roles.push(CommentRole::Ordinary);
        }
        block.roles = roles;
    }

    // ---- section candidates ----
    let line_ignorable: Vec<bool> = (0..total_lines)
        .map(|i| {
            if lexed.lines_text[i].trim().is_empty() || lexed.directive_lines[i] {
                return true;
            }
            let (has_code, has_comment) = lexed.line_info[i];
            if has_comment && !has_code {
                // Ignorable when every fragment covering the line is
                // title-less (separator-only, bare number, ...).
                return fragments
                    .iter()
                    .filter(|f| f.range.start - 1 <= i && i <= f.range.end - 1)
                    .all(|f| !f.text_lines.iter().any(|t| t.chars().any(|c| c.is_alphabetic())));
            }
            false
        })
        .collect();

    let titled: Vec<usize> =
        blocks.iter().enumerate().filter(|(_, b)| b.title.is_some()).map(|(i, _)| i).collect();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for &bi in &titled {
        let merge = match groups.last() {
            Some(group) => {
                let prev = &blocks[*group.last().unwrap()];
                let cur = &blocks[bi];
                if prev.block_comment || cur.block_comment {
                    false
                } else {
                    let mut code_between = false;
                    for i in prev.range.end..cur.range.start - 1 {
                        if lexed.line_info[i].0 && !line_ignorable[i] {
                            code_between = true;
                            break;
                        }
                    }
                    !code_between
                }
            }
            None => false,
        };
        if merge {
            groups.last_mut().unwrap().push(bi);
        } else {
            groups.push(vec![bi]);
        }
    }

    let mut candidates: Vec<SectionCandidate> = Vec::with_capacity(groups.len());
    for (gi, group) in groups.iter().enumerate() {
        let first = &blocks[group[0]];
        let last = &blocks[group[group.len() - 1]];
        let header_range = LineRange::new(first.range.start, last.range.end);
        let limit = if gi + 1 < groups.len() {
            blocks[groups[gi + 1][0]].range.start - 1 // 0-based exclusive bound
        } else {
            total_lines
        };
        // Association: from the header to the line before the next
        // candidate, stopping early at a clear dedent boundary.
        let mut end_idx = limit.saturating_sub(1);
        let mut seen_code = false;
        let mut i = header_range.end; // 0-based first line after header
        while i < limit {
            if lexed.line_info[i].0 {
                if seen_code
                    && crate::rules::indent_of(&lexed.lines_text[i]) < first.indent
                    && !is_closing_line(&lexed.lines_text[i])
                {
                    end_idx = i - 1;
                    break;
                }
                seen_code = true;
            }
            i += 1;
        }
        while end_idx > header_range.end - 1 && line_ignorable[end_idx] {
            end_idx -= 1;
        }
        let range = LineRange::new(header_range.start, end_idx + 1);
        let following_code_range = {
            let code_lines: Vec<usize> = (header_range.end..=end_idx)
                .filter(|&i| lexed.line_info[i].0)
                .collect();
            match (code_lines.first(), code_lines.last()) {
                (Some(&a), Some(&b)) => Some(LineRange::new(a + 1, b + 1)),
                _ => None,
            }
        };
        let structured = is_structured_title(
            &lexed.lines_text[first.range.start - 1],
            first.title.as_deref().unwrap_or(""),
            &fragments[first.fragments[0]].marker,
        );
        candidates.push(SectionCandidate {
            title: first.title.clone().unwrap_or_default(),
            title_block: group[0],
            header_blocks: group.clone(),
            header_range,
            range,
            following_code_range,
            indent: first.indent,
            structured,
        });
    }
    // Mark candidate title blocks with the section-marker role and
    // propagate block roles to their fragments.
    for candidate in &candidates {
        let block = &mut blocks[candidate.title_block];
        if !block.roles.contains(&CommentRole::LogicalSectionMarker) {
            block.roles.push(CommentRole::LogicalSectionMarker);
        }
        let role_count = block.roles.len();
        block.roles.retain(|r| *r != CommentRole::Ordinary || role_count == 1);
    }
    for block in &blocks {
        for &fi in &block.fragments {
            fragments[fi].roles = block.roles.clone();
        }
    }

    // ---- unassociated code ----
    let mut covered = vec![false; total_lines];
    for candidate in &candidates {
        for i in candidate.range.start - 1..candidate.range.end {
            covered[i] = true;
        }
    }
    let mut unassociated = Vec::new();
    let mut i = 0;
    while i < total_lines {
        if covered[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < total_lines && !covered[i] {
            i += 1;
        }
        let code: Vec<usize> = (start..i).filter(|&j| lexed.line_info[j].0).collect();
        if let (Some(&a), Some(&b)) = (code.first(), code.last()) {
            unassociated.push(LineRange::new(a + 1, b + 1));
        }
    }
    let leading_code_range = match (candidates.first(), unassociated.first()) {
        (Some(first), Some(span)) if span.end < first.range.start => Some(*span),
        _ => None,
    };

    let lines = lexed
        .line_info
        .iter()
        .enumerate()
        .map(|(i, &(has_code, has_comment))| LineClassification {
            range: LineRange::new(i + 1, i + 1),
            kind: match (has_code, has_comment) {
                (false, false) => LineKind::Blank,
                (true, false) => LineKind::Code,
                (false, true) => LineKind::Comment,
                (true, true) => LineKind::Mixed,
            },
            has_code,
            has_comment,
        })
        .collect();

    CommentExtraction {
        language: Some(language),
        supported: true,
        total_lines,
        lines,
        fragments,
        blocks,
        section_candidates: candidates,
        leading_code_range,
        unassociated_code_ranges: unassociated,
    }
}

fn make_block(
    lexed: &Lexed,
    fragments: &[CommentFragment],
    frag_indices: Vec<usize>,
    block_comment: bool,
) -> CommentBlock {
    let first = &fragments[frag_indices[0]];
    let last = &fragments[frag_indices[frag_indices.len() - 1]];
    let range = LineRange::new(first.range.start, last.range.end);
    let raw_text = lexed.lines_text[range.start - 1..range.end].join("\n");
    let text_lines: Vec<String> =
        frag_indices.iter().flat_map(|&fi| fragments[fi].text_lines.clone()).collect();
    let title = title_from_text_lines(&text_lines);
    CommentBlock {
        range,
        block_comment,
        fragments: frag_indices,
        raw_text,
        text_lines,
        title,
        indent: crate::rules::indent_of(&lexed.lines_text[range.start - 1]),
        roles: vec![CommentRole::Ordinary],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract(text: &str, language: &str) -> CommentExtraction {
        extract_comments(SourceInput::new(text).with_language(language))
    }

    #[test]
    fn tsx_resolves_to_the_typescript_comment_syntax() {
        // The port's language-id adapter: the main library
        // line's own `tsx` id canonicalizes to typescript.
        let out = extract("// Section title\nconst a = 1;\n", "tsx");
        assert!(out.supported);
        assert_eq!(out.language.as_deref(), Some("typescript"));
        assert_eq!(out.section_candidates.len(), 1);
        assert_eq!(out.section_candidates[0].title, "Section title");
    }

    #[test]
    fn scss_and_less_resolve_to_c_style_comments() {
        // The port's language-id adapter: both ids are new
        // since this module was written (split out of css);
        // both languages have // and /* */ comments.
        for lang in ["scss", "less"] {
            let out = extract("// Section title\n.a { color: red; }\n", lang);
            assert!(out.supported, "{lang} resolves");
            assert_eq!(out.section_candidates.len(), 1, "{lang} candidates");
        }
        // Plain CSS has no // comments: the line is code
        // there, and only the block comment counts.
        let out = extract("/* Section title */\n.a { color: red; }\n", "css");
        assert!(out.supported);
        assert_eq!(out.section_candidates.len(), 1);
        let out = extract("// not a css comment\n.a { color: red; }\n", "css");
        assert_eq!(out.section_candidates.len(), 0);
    }

    #[test]
    fn html_resolves_to_the_html_comment_syntax() {
        let out = extract("<!-- Section title -->\n<p>x</p>\n", "html");
        assert!(out.supported);
        assert_eq!(out.section_candidates.len(), 1);
    }

    #[test]
    fn trailing_comments_are_not_blocks() {
        let out = extract("x = 1  # trailing\n# Section\ny = 2\n", "python");
        assert_eq!(out.blocks.len(), 1);
        assert_eq!(out.section_candidates.len(), 1);
        assert_eq!(out.section_candidates[0].range, LineRange::new(2, 3));
        assert!(out.fragments.iter().any(|f| f.placement == CommentPlacement::Trailing));
    }

    #[test]
    fn comment_markers_inside_strings_are_ignored() {
        let out = extract("s = \"# not a comment\"\n# Real section\nx = 1\n", "python");
        assert_eq!(out.blocks.len(), 1);
        assert_eq!(out.blocks[0].title.as_deref(), Some("Real section"));
        assert_eq!(out.lines[0].kind, LineKind::Code);
    }

    #[test]
    fn leading_code_is_not_attributed_to_first_candidate() {
        let out = extract("import os\n\n# First task\nx = 1\n", "python");
        assert_eq!(out.section_candidates[0].range.start, 3);
        assert_eq!(out.leading_code_range, Some(LineRange::new(1, 1)));
    }
}

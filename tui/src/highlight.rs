//! Syntax highlighting for expanded body lines (Step 0.5).
//!
//! Hand-rolled on the tree-sitter core `Query`/`QueryCursor`
//! API (the pinned core, tree-sitter 0.27.2, has no built-in
//! highlighter in its Rust binding, and the
//! `tree-sitter-highlight` crate is deliberately not a
//! dependency). For a file whose language has a linked grammar,
//! the language's own highlights query — the constant its
//! grammar crate ships — runs over a fresh parse, and the
//! captures are resolved into per-line styled spans.
//!
//! Design points:
//!
//! * The grammar is the library's: `rrg::tier1::language_for`
//!   picks the same `Language` the outline pipeline parses
//!   with (TypeScript for `.ts`, TSX for `.tsx`), so the
//!   highlight parse cannot drift from the outline parse. Only
//!   the query strings live here, one per language id.
//! * Text predicates (`#eq?`, `#match?`, `#any-of?` and their
//!   negations) are evaluated by the core binding itself via
//!   `QueryMatch::satisfies_text_predicates`. General
//!   predicates the core does not evaluate (`#is-not?`, zig's
//!   `#lua-match?`) are ignored, so a few patterns apply
//!   slightly more broadly than in an editor — captures still
//!   land in the right group, just with looser gating.
//! * Injection queries are NOT run in this step: a language
//!   embedded in another (JS in HTML, etc.) gets only the host
//!   language's highlighting. Known limitation, accepted for
//!   0.5.
//! * Overlapping captures resolve the way the reference
//!   highlighter (tree-sitter-highlight) resolves them —
//!   this engine's span output was verified against that
//!   crate's event stream on contested fixtures. Captures
//!   are taken from `QueryCursor::captures` (NOT `matches`:
//!   the two iterators order same-position captures
//!   differently, and only `captures` matches the
//!   reference), painted in (start, longest-first) order
//!   with the iterator's order preserved at identical
//!   ranges, later paint winning. So a capture that starts
//!   later, or a shorter capture at the same start, paints
//!   over an enclosing one, and at an identical range the
//!   capture the iterator emits last — the specific,
//!   often predicate-gated one (`@constant` for `MAX`,
//!   `@constructor` for a class name) — paints over the
//!   blanket `(identifier) @variable` catch-all. One
//!   consequence, faithfully reproduced: Go method names
//!   and definitions come out `@property` / `@variable`,
//!   not function — the reference highlighter produces
//!   exactly the same for this query, whose blanket
//!   patterns are emitted after its function patterns.
//!   Captures whose name
//!   maps to no group are not painted at all (e.g. `@spell`
//!   inside a comment must not unstyle the comment), while
//!   groups with a plain style (`variable`, `operator`) DO
//!   paint, so an interpolated variable inside a template
//!   string drops back to plain inside the string's span.
//! * Spans are computed once per file open (one parse + one
//!   query pass) and stored per source line; rendering only
//!   reads the spans of the rows it draws.
//!
//! Languages with no grammar (profile tier: PowerShell,
//! Julia, …; generic tier; unknown languages) get `None`
//! from THIS engine. Three of them — PowerShell, Julia, HCL
//! — are covered instead by the syntect fallback
//! (`crate::fallback`), reached through
//! `highlight_with_fallback`; the rest render exactly as in
//! Step 0 — plain.

use std::borrow::Cow;

use ratatui::style::{Color, Modifier, Style};
use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator as _};

/// The style groups of the one default scheme: the capture
/// families it distinguishes. Deliberately small — ten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Keyword,
    String,
    Comment,
    Function,
    Type,
    Constant,
    Property,
    Variable,
    Operator,
    Tag,
}

impl Group {
    /// All ten groups, in declaration order — the stable
    /// order the theme file and the `--theme` listing use.
    pub const ALL: [Group; 10] = [
        Group::Keyword,
        Group::String,
        Group::Comment,
        Group::Function,
        Group::Type,
        Group::Constant,
        Group::Property,
        Group::Variable,
        Group::Operator,
        Group::Tag,
    ];

    /// The group's index in `ALL` (its slot in a theme).
    pub fn index(self) -> usize {
        self as usize
    }

    /// The group's lowercase theme-file name.
    pub fn name(self) -> &'static str {
        match self {
            Group::Keyword => "keyword",
            Group::String => "string",
            Group::Comment => "comment",
            Group::Function => "function",
            Group::Type => "type",
            Group::Constant => "constant",
            Group::Property => "property",
            Group::Variable => "variable",
            Group::Operator => "operator",
            Group::Tag => "tag",
        }
    }

    /// The group with a theme-file name, if any.
    pub fn from_name(name: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|g| g.name() == name)
    }

    /// The group's style in the default scheme: named ANSI
    /// colours only (no RGB), so the scheme survives light
    /// and dark terminals alike.
    pub fn style(self) -> Style {
        let style = Style::default();
        match self {
            Group::Keyword => style.fg(Color::Magenta),
            Group::String => style.fg(Color::Green),
            Group::Comment => style
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
            Group::Function => style.fg(Color::Blue),
            Group::Type => style.fg(Color::Yellow),
            Group::Constant => style.fg(Color::Cyan),
            Group::Property => style.fg(Color::LightBlue),
            Group::Variable => style,
            Group::Operator => style,
            Group::Tag => style.fg(Color::Red),
        }
    }
}

/// One styled span: `(start_char, end_char, group)` over a
/// line's text, in character offsets.
pub type LineSpan = (usize, usize, Group);

/// The styled spans of one file: one entry per source line
/// (same indexing as the viewer's `lines`), each a sorted,
/// non-overlapping list of spans over that line's raw text.
#[derive(Debug, Clone, PartialEq)]
pub struct FileHighlights {
    pub lines: Vec<Vec<LineSpan>>,
}

impl FileHighlights {
    /// The spans of a 1-based source line (empty when the line
    /// carries no styling).
    pub fn line(&self, line_no: usize) -> &[LineSpan] {
        line_no
            .checked_sub(1)
            .and_then(|i| self.lines.get(i))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

/// Map a tree-sitter capture name to a style group, by its
/// root component (`keyword.control.conditional` → `keyword`),
/// with the conventional roots of both the current and the
/// older capture vocabularies. `None` for names the scheme
/// does not style (`spell`, `none`, `text`, `markup`, …) —
/// those captures are dropped, never painted.
pub fn group_for(capture_name: &str) -> Option<Group> {
    let root = capture_name.split('.').next().unwrap_or("");
    Some(match root {
        "keyword" | "include" | "preproc" | "define" | "storageclass" | "conditional"
        | "repeat" | "exception" | "debug" => Group::Keyword,
        "string" => Group::String,
        "comment" => Group::Comment,
        "function" | "method" => Group::Function,
        "type" | "constructor" | "namespace" | "module" | "interface" => Group::Type,
        "constant" | "number" | "float" | "boolean" | "character" | "label" | "escape" => {
            Group::Constant
        }
        "property" | "field" | "attribute" => Group::Property,
        "variable" | "parameter" => Group::Variable,
        "operator" | "punctuation" | "delimiter" => Group::Operator,
        "tag" => Group::Tag,
        _ => return None,
    })
}

/// The highlights query for a language id (the ids are
/// `rrg`'s, from `rrg::detect`): the constant the language's
/// grammar crate ships. Four crates name it `HIGHLIGHT_QUERY`
/// (singular): bash, c, cpp, javascript; the rest use
/// `HIGHLIGHTS_QUERY`.
///
/// Three languages' queries are *layers*, authored to be
/// concatenated over a base query (the composition editors
/// use): JavaScript's JSX query over its main query (one
/// grammar, JSX included — the crate ships the JSX patterns
/// as a second constant for exactly this); C++'s query,
/// which holds only the C++-specific patterns, over C's;
/// and TypeScript's, which holds only types, parameters
/// and the TS-only keywords, over JavaScript's. (The JSX
/// layer is NOT added for TypeScript: its patterns name
/// node types the TypeScript grammar — the one `rrg` links
/// for `.ts` — does not have, and would fail the whole
/// query. It IS added for `tsx`, whose grammar has them.)
fn query_source(lang: &str) -> Option<Cow<'static, str>> {
    let q: Cow<'static, str> = match lang {
        "rust" => Cow::Borrowed(tree_sitter_rust::HIGHLIGHTS_QUERY),
        "python" => Cow::Borrowed(tree_sitter_python::HIGHLIGHTS_QUERY),
        "javascript" => Cow::Owned(format!(
            "{}\n{}",
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
        )),
        "typescript" => Cow::Owned(format!(
            "{}\n{}",
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY
        )),
        "tsx" => Cow::Owned(format!(
            "{}\n{}\n{}",
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
        )),
        "go" => Cow::Borrowed(tree_sitter_go::HIGHLIGHTS_QUERY),
        "c" => Cow::Borrowed(tree_sitter_c::HIGHLIGHT_QUERY),
        "cpp" => Cow::Owned(format!(
            "{}\n{}",
            tree_sitter_c::HIGHLIGHT_QUERY,
            tree_sitter_cpp::HIGHLIGHT_QUERY
        )),
        "java" => Cow::Borrowed(tree_sitter_java::HIGHLIGHTS_QUERY),
        "csharp" => Cow::Borrowed(tree_sitter_c_sharp::HIGHLIGHTS_QUERY),
        "ruby" => Cow::Borrowed(tree_sitter_ruby::HIGHLIGHTS_QUERY),
        "php" => Cow::Borrowed(tree_sitter_php::HIGHLIGHTS_QUERY),
        "swift" => Cow::Borrowed(tree_sitter_swift::HIGHLIGHTS_QUERY),
        "scala" => Cow::Borrowed(tree_sitter_scala::HIGHLIGHTS_QUERY),
        "haskell" => Cow::Borrowed(tree_sitter_haskell::HIGHLIGHTS_QUERY),
        "lua" => Cow::Borrowed(tree_sitter_lua::HIGHLIGHTS_QUERY),
        "r" => Cow::Borrowed(tree_sitter_r::HIGHLIGHTS_QUERY),
        "shell" => Cow::Borrowed(tree_sitter_bash::HIGHLIGHT_QUERY),
        "zig" => Cow::Borrowed(tree_sitter_zig::HIGHLIGHTS_QUERY),
        "dart" => Cow::Borrowed(tree_sitter_dart::HIGHLIGHTS_QUERY),
        "elixir" => Cow::Borrowed(tree_sitter_elixir::HIGHLIGHTS_QUERY),
        "erlang" => Cow::Borrowed(tree_sitter_erlang::HIGHLIGHTS_QUERY),
        "css" => Cow::Borrowed(tree_sitter_css::HIGHLIGHTS_QUERY),
        "html" => Cow::Borrowed(tree_sitter_html::HIGHLIGHTS_QUERY),
        _ => return None,
    };
    Some(q)
}

/// True when a highlights query exists for this language
/// id — the colour-side companion to
/// `rrg::tier1::has_grammar` (the two currently name the
/// same 24 ids; the help page's language list intersects
/// them, and its tests pin that they agree).
pub fn supports(lang: &str) -> bool {
    query_source(lang).is_some()
}

/// Highlight one file: parse `lines` (the viewer's normalized
/// source lines, joined with `\n`) with the grammar for
/// `lang` and run its highlights query. `None` when the
/// language has no grammar, the query fails to compile
/// against the pinned core, or the parse fails — the caller
/// renders plain, exactly as in Step 0. A single language's
/// failure never affects any other.
pub fn highlight(lang: &str, lines: &[String]) -> Option<FileHighlights> {
    let language = rrg::tier1::language_for(lang)?;
    let query_src = query_source(lang)?;
    let query = Query::new(&language, &query_src).ok()?;
    let source = lines.join("\n");
    let mut parser = Parser::new();
    parser.set_language(&language).ok()?;
    let tree = parser.parse(&source, None)?;
    let bytes = source.as_bytes();
    let names = query.capture_names();

    // Collect the captures of every match whose text
    // predicates hold, as byte ranges + group, in
    // `captures()` iterator order. The iterator yields one
    // (match, capture) pair at a time and may yield the
    // same match repeatedly, so predicate verdicts are
    // cached per match id.
    let mut captures: Vec<(usize, usize, Group)> = Vec::new();
    let mut cursor = QueryCursor::new();
    let mut iter = cursor.captures(&query, tree.root_node(), bytes);
    let mut buf1: Vec<u8> = Vec::new();
    let mut buf2: Vec<u8> = Vec::new();
    let mut provider = bytes;
    let mut verdicts: std::collections::HashMap<u32, bool> = std::collections::HashMap::new();
    while let Some((m, cap_idx)) = iter.next() {
        let ok = *verdicts.entry(m.id()).or_insert_with(|| {
            m.satisfies_text_predicates(&query, &mut buf1, &mut buf2, &mut provider)
        });
        if !ok {
            continue;
        }
        let cap = m.captures()[*cap_idx];
        let Some(group) = group_for(names[cap.index as usize]) else {
            continue;
        };
        let (start, end) = (cap.node.start_byte(), cap.node.end_byte());
        if start < end {
            captures.push((start, end, group));
        }
    }

    // Resolve overlaps by painting: sort so enclosing
    // captures paint first (start ascending; at the same
    // start, the longer range first — the sort is stable,
    // so identical ranges keep iterator order and the
    // capture emitted last paints last and wins), then
    // paint byte by byte; later paint overwrites, so the
    // most specific capture wins.
    captures.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    let mut painted: Vec<Option<Group>> = vec![None; bytes.len()];
    for (start, end, group) in &captures {
        for cell in &mut painted[*start..*end] {
            *cell = Some(*group);
        }
    }

    // Split the painted bytes into per-line character spans:
    // a character takes the group of its first byte; runs of
    // equal group merge.
    let mut out: Vec<Vec<LineSpan>> = Vec::with_capacity(lines.len());
    let mut offset = 0usize;
    for line in lines {
        let mut spans: Vec<LineSpan> = Vec::new();
        let mut run: Option<(usize, Group)> = None;
        for (ci, (bi, _)) in line.char_indices().enumerate() {
            let g = painted[offset + bi];
            match (run, g) {
                (Some((_, rg)), Some(ng)) if rg == ng => {}
                (Some((st, rg)), next) => {
                    spans.push((st, ci, rg));
                    run = next.map(|ng| (ci, ng));
                }
                (None, next) => run = next.map(|ng| (ci, ng)),
            }
        }
        if let Some((st, rg)) = run {
            spans.push((st, line.chars().count(), rg));
        }
        out.push(spans);
        offset += line.len() + 1; // the '\n' the join inserted
    }
    Some(FileHighlights { lines: out })
}

/// Whether `lang` is served by the syntect fallback engine
/// (`crate::fallback`): the languages with no tree-sitter
/// grammar that the fallback covers — PowerShell, Julia,
/// HCL, Markdown. The editor's session setup consults this to keep
/// fallback languages on the Static span provider (the
/// fallback pass is far too heavy to re-run per edit; see
/// `crate::fallback`'s module docs).
pub fn is_fallback_lang(lang: &str) -> bool {
    crate::fallback::supports(lang)
}

/// Highlight one file with the best available engine: the
/// tree-sitter engine above where a grammar exists, the
/// syntect fallback (`crate::fallback`) for the languages
/// it covers. This is the entry point the open / reload /
/// save paths use. The editor's LIVE re-highlight path
/// deliberately keeps using `highlight` alone: for fallback
/// languages it returns `None` there, the live provider
/// keeps its previous spans, and — the session setup having
/// never constructed a live provider for them at all — the
/// question does not arise in practice.
pub fn highlight_with_fallback(lang: &str, lines: &[String]) -> Option<FileHighlights> {
    highlight(lang, lines).or_else(|| crate::fallback::highlight(lang, lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hl(lang: &str, src: &str) -> FileHighlights {
        let lines: Vec<String> = src.lines().map(str::to_string).collect();
        highlight(lang, &lines).unwrap_or_else(|| panic!("no highlights for {lang}"))
    }

    #[test]
    fn group_mapping_roots_and_dotted_names() {
        assert_eq!(group_for("keyword"), Some(Group::Keyword));
        assert_eq!(group_for("keyword.control.conditional"), Some(Group::Keyword));
        assert_eq!(group_for("keyword.operator"), Some(Group::Keyword));
        assert_eq!(group_for("string"), Some(Group::String));
        assert_eq!(group_for("string.special.key"), Some(Group::String));
        assert_eq!(group_for("string.escape"), Some(Group::String));
        assert_eq!(group_for("comment.documentation"), Some(Group::Comment));
        assert_eq!(group_for("function.method.call"), Some(Group::Function));
        assert_eq!(group_for("function.builtin"), Some(Group::Function));
        assert_eq!(group_for("type.builtin"), Some(Group::Type));
        assert_eq!(group_for("constructor"), Some(Group::Type));
        assert_eq!(group_for("constant.builtin"), Some(Group::Constant));
        assert_eq!(group_for("number"), Some(Group::Constant));
        assert_eq!(group_for("property"), Some(Group::Property));
        assert_eq!(group_for("variable.parameter"), Some(Group::Variable));
        assert_eq!(group_for("variable.builtin"), Some(Group::Variable));
        assert_eq!(group_for("punctuation.bracket"), Some(Group::Operator));
        assert_eq!(group_for("operator"), Some(Group::Operator));
        assert_eq!(group_for("tag"), Some(Group::Tag));
        // Unstyled names are dropped, never painted.
        assert_eq!(group_for("spell"), None);
        assert_eq!(group_for("none"), None);
        assert_eq!(group_for("text.title"), None);
        assert_eq!(group_for("markup.heading"), None);
        assert_eq!(group_for("local.definition"), None);
    }

    #[test]
    fn inner_capture_paints_over_enclosing() {
        // JS template interpolation: the template literal is
        // one @string span, and the interpolated identifier is
        // captured inside it — the inner capture must paint
        // over the string's span (here with Variable, the
        // plain group), not be swallowed by it.
        let h = hl("javascript", "const s = `a ${x} b`;");
        let spans = h.line(1);
        // The template string is styled String, with the
        // interpolated identifier painted back to Variable.
        assert!(
            spans.iter().any(|&(_, _, g)| g == Group::String),
            "template string styled: {spans:?}"
        );
        assert!(
            spans.iter().any(|&(_, _, g)| g == Group::Variable),
            "interpolation painted over the string: {spans:?}"
        );
    }

    #[test]
    fn multiline_capture_splits_per_line() {
        let h = hl("rust", "/* one\ntwo */\nfn f() {}");
        assert_eq!(h.line(1), vec![(0, 6, Group::Comment)]);
        assert_eq!(h.line(2), vec![(0, 6, Group::Comment)]);
        assert!(h.line(3).iter().any(|&(_, _, g)| g == Group::Keyword));
    }

    #[test]
    fn html_query_paints_tags_and_attributes() {
        let h = hl("html", "<article class=\"card\">\n  <p>hi</p>\n</article>");
        let spans = h.line(1);
        assert!(
            spans.iter().any(|&(_, _, g)| g == Group::Tag),
            "tag name painted: {spans:?}"
        );
        assert!(
            spans.iter().any(|&(_, _, g)| g == Group::Property),
            "attribute name painted: {spans:?}"
        );
        assert!(
            spans.iter().any(|&(_, _, g)| g == Group::String),
            "attribute value painted: {spans:?}"
        );
    }

    #[test]
    fn css_query_paints_properties_and_tags() {
        let h = hl("css", ".card {\n  color: red;\n}\n");
        let spans = h.line(2);
        assert!(
            spans.iter().any(|&(_, _, g)| g == Group::Property),
            "property name painted: {spans:?}"
        );
        let spans = h.line(1);
        assert!(
            spans.iter().any(|&(_, _, g)| g == Group::Property),
            "class selector painted: {spans:?}"
        );
    }

    #[test]
    fn tsx_query_compiles_and_paints_jsx() {
        // The three-layer TSX composition (JS + TS + JSX) must
        // compile against the TSX grammar — the plan flagged this
        // as a test, not an assumption — and JSX tag names must
        // land in the Tag group.
        let h = hl(
            "tsx",
            "export function C() {\n  return <article className=\"x\">hi</article>;\n}",
        );
        let spans = h.line(2);
        assert!(
            spans.iter().any(|&(_, _, g)| g == Group::Tag),
            "jsx tag painted: {spans:?}"
        );
        assert!(
            spans.iter().any(|&(_, _, g)| g == Group::String),
            "attribute string painted: {spans:?}"
        );
    }

    #[test]
    fn no_grammar_languages_fall_back() {
        let lines: Vec<String> = vec!["function Get-X {}".to_string()];
        assert!(highlight("powershell", &lines).is_none());
        assert!(highlight("julia", &lines).is_none());
        assert!(highlight("totally-unknown", &lines).is_none());
    }
}

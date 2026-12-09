//! Tier 1: tree-sitter extraction (primary tier).
//!
//! Generic selection policy (no per-language kind table): a named
//! node is a section when it has a `name` field and a `body`-like
//! field (or contains a block) and spans more than one line. The
//! small per-language exceptions live as data in
//! [`src/overrides.toml`](overrides.toml) (embedded with
//! `include_str!`): name-field fallbacks (Rust `impl`, C/C++
//! declarators, Dart signatures), extra section shapes (JS/TS arrow
//! consts, Elixir `def` calls, Zig containers, R assignments), and
//! the generic-tier handlers for Markdown/JSON/YAML/TOML.
//!
//! Shape rules, all generic:
//! * Wrapper nodes (`decorated_definition`, `template_declaration`,
//!   `export_statement`, `*_declaration` wrappers) extend the range
//!   of the single section they wrap, so decorators, templates and
//!   `export` keywords are inside the section's range.
//! * Comment nodes immediately above a section attach as its
//!   comment (first sentence, `--comment-len` truncation at render
//!   time); `//!`/`/*!` inner docs and leading docstrings attach
//!   when no outer comment does. License-looking comments never
//!   attach (P1 rule, verified here too).
//! * Consecutive top-level import nodes group into one synthetic
//!   `imports` section; every other uncovered line becomes a gap
//!   leaf, so the partition guarantee holds.
//! * Health check: the share of lines inside ERROR/MISSING nodes
//!   above `error_share_fallback` (default 25%) falls the whole file
//!   back to the generic tier; a file whose grammar yields zero
//!   sections falls back too. A parse timeout (default 5 s) also
//!   falls back instead of hanging.
//! * Traversal is iterative (explicit stack) and section-tree
//!   building is arena-based, so 10,000-level nesting cannot
//!   overflow the stack (see the nesting test below).
//! * One parser is reused per thread (rayon workers included);
//!   only the grammar for the file's language is initialized.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;
use tree_sitter::{Language, Node, Parser, Tree};

use crate::model::{Section, Tier};
use crate::rules::{
    comment_block_sentence, first_sentence, is_blank, looks_like_license, normalize_lines,
    normalize_ws, postprocess, strip_comment,
};

// ---------------------------------------------------------------------
// Options / outcome.
// ---------------------------------------------------------------------

/// Options for the tree-sitter tier.
#[derive(Debug, Clone)]
pub struct Tier1Options {
    /// Language id (must have a linked grammar; see [`has_grammar`]).
    pub lang: String,
    /// Split leaf sections longer than this many lines.
    pub max_section_lines: usize,
    /// Merge runs of at least this many one-line same-kind sections.
    pub merge_run_min: usize,
    /// Fall back to the generic tier when more than this share of
    /// the file's lines sit inside ERROR/MISSING nodes.
    pub error_share_fallback: f64,
    /// Hard cap on one parse, in microseconds (tree-sitter timeout).
    pub parse_timeout_micros: u64,
    /// Show comments as their own sections instead of attaching
    /// them to the following declaration (`--standalone-comments`).
    pub standalone_comments: bool,
    /// Show comments in the outline (`--show-comments`). Off by
    /// default: no trailing `// ...` annotation on items, and no
    /// `comment` sections for unattached comment blocks. Comment
    /// lines are treated as blank for gap purposes.
    pub show_comments: bool,
}

/// Share of error lines above which the whole file falls back.
pub const DEFAULT_ERROR_SHARE_FALLBACK: f64 = 0.25;
/// Parse timeout: 5 seconds. A pathological file cannot hang the
/// run; on timeout the file falls back to the generic tier.
pub const DEFAULT_PARSE_TIMEOUT_MICROS: u64 = 5_000_000;

impl Default for Tier1Options {
    fn default() -> Self {
        Self {
            lang: "rust".to_string(),
            max_section_lines: crate::model::defaults::MAX_LEAF_LINES,
            merge_run_min: crate::model::defaults::MERGE_RUN_MIN,
            error_share_fallback: DEFAULT_ERROR_SHARE_FALLBACK,
            parse_timeout_micros: DEFAULT_PARSE_TIMEOUT_MICROS,
            standalone_comments: false,
            show_comments: false,
        }
    }
}

/// Outcome of a tree-sitter outline: the finalized tree plus the
/// post-processing counts and fallback bookkeeping (for `--stats`
/// and for the CLI's tier reporting).
#[derive(Debug)]
pub struct Tier1Outcome {
    pub sections: Vec<Section>,
    pub splits: usize,
    pub merges: usize,
    /// `Treesitter` on success, `Generic` when the file fell back.
    pub tier: Tier,
    /// Lines inside ERROR/MISSING nodes of the tree-sitter parse
    /// (0 when the parse itself failed or timed out).
    pub error_region_lines: usize,
    /// True when the generic tier produced these sections instead.
    pub fallback: bool,
    /// Why the file fell back (`None` on success).
    pub fallback_reason: Option<&'static str>,
}

// ---------------------------------------------------------------------
// Grammar table: lazy init, one parser per thread.
// ---------------------------------------------------------------------

/// The tree-sitter [`Language`] for a language id, or `None` when
/// no grammar is linked for it. Only the requested grammar is
/// initialized — grammars are never all loaded up front.
pub fn language_for(lang: &str) -> Option<Language> {
    // TypeScript uses LANGUAGE_TYPESCRIPT (.ts); `.tsx` is its own
    // language id and uses LANGUAGE_TSX from the same crate, so JSX
    // parses cleanly instead of producing ERROR nodes that tripped
    // the health check (see docs/archive/early-development/ASSUMPTIONS.md #35).
    let lang_fn = match lang {
        "rust" => tree_sitter_rust::LANGUAGE,
        "python" => tree_sitter_python::LANGUAGE,
        "javascript" => tree_sitter_javascript::LANGUAGE,
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX,
        "go" => tree_sitter_go::LANGUAGE,
        "c" => tree_sitter_c::LANGUAGE,
        "cpp" => tree_sitter_cpp::LANGUAGE,
        "java" => tree_sitter_java::LANGUAGE,
        "csharp" => tree_sitter_c_sharp::LANGUAGE,
        "ruby" => tree_sitter_ruby::LANGUAGE,
        "php" => tree_sitter_php::LANGUAGE_PHP,
        "swift" => tree_sitter_swift::LANGUAGE,
        "scala" => tree_sitter_scala::LANGUAGE,
        "haskell" => tree_sitter_haskell::LANGUAGE,
        "lua" => tree_sitter_lua::LANGUAGE,
        "r" => tree_sitter_r::LANGUAGE,
        "shell" => tree_sitter_bash::LANGUAGE,
        "zig" => tree_sitter_zig::LANGUAGE,
        "dart" => tree_sitter_dart::LANGUAGE,
        "elixir" => tree_sitter_elixir::LANGUAGE,
        "erlang" => tree_sitter_erlang::LANGUAGE,
        "css" => tree_sitter_css::LANGUAGE,
        "html" => tree_sitter_html::LANGUAGE,
        _ => return None,
    };
    Some(lang_fn.into())
}

/// True when a grammar is linked for this language id.
pub fn has_grammar(lang: &str) -> bool {
    language_for(lang).is_some()
}

thread_local! {
    /// One parser reused per thread (rayon workers included). The
    /// language is (re)set on every parse; the timeout is too.
    static PARSER: RefCell<Parser> = RefCell::new(Parser::new());
}

/// Parse `source` with the grammar for `lang`. Returns `None` when
/// there is no grammar, the language cannot be set, or the parse
/// exceeded `timeout_micros` (tree-sitter 0.27 has no
/// `set_timeout_micros`; the timeout is a progress callback that
/// halts the parse, which then returns `None`).
pub fn parse_source(lang: &str, source: &str, timeout_micros: u64) -> Option<Tree> {
    let language = language_for(lang)?;
    PARSER.with(|cell| {
        let mut parser = cell.borrow_mut();
        parser.set_language(&language).ok()?;
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_micros(timeout_micros);
        let bytes = source.as_bytes();
        let mut progress = |_state: &tree_sitter::ParseState| {
            if std::time::Instant::now() >= deadline {
                std::ops::ControlFlow::Break(())
            } else {
                std::ops::ControlFlow::Continue(())
            }
        };
        let options = tree_sitter::ParseOptions::default().progress_callback(&mut progress);
        parser.parse_with_options(
            &mut |i, _| {
                if i < bytes.len() {
                    &bytes[i..]
                } else {
                    Default::default()
                }
            },
            None,
            Some(options),
        )
    })
}

/// Parse Rust source with the tree-sitter Rust grammar.
/// Returns `None` only if the parser cannot be constructed or the
/// language cannot be set — both are bugs, never input-dependent.
/// (tree-sitter never fails on input: unparseable input yields ERROR nodes.)
pub fn parse_rust(source: &str) -> Option<Tree> {
    parse_source("rust", source, DEFAULT_PARSE_TIMEOUT_MICROS)
}

// ---------------------------------------------------------------------
// Health check: lines inside ERROR / MISSING nodes.
// ---------------------------------------------------------------------

/// Number of distinct lines covered by ERROR or MISSING nodes in
/// the tree (iterative walk; error nodes are anonymous in most
/// grammars, so `is_named` is not consulted here).
pub fn error_region_lines(tree: &Tree, total_lines: usize) -> usize {
    if total_lines == 0 || !tree.root_node().has_error() {
        return 0;
    }
    let mut covered = vec![false; total_lines + 1];
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.is_error() || node.is_missing() {
            let start = node.start_position().row + 1;
            let end = node_end_line(&node);
            for line in start..=end.min(total_lines) {
                covered[line] = true;
            }
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    covered.iter().filter(|&&b| b).count()
}

/// Count named nodes in the whole tree (iterative walk). Used by the
/// smoke test and, later, by `--stats`.
pub fn count_named_nodes(tree: &Tree) -> usize {
    let mut n = 0;
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.is_named() {
            n += 1;
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    n
}

/// True if the tree contains at least one named node of the given kind.
pub fn contains_named_kind(tree: &Tree, kind: &str) -> bool {
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.is_named() && node.kind() == kind {
            return true;
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

// ---------------------------------------------------------------------
// Override table (embedded TOML, parsed once).
// ---------------------------------------------------------------------

#[derive(Debug, Deserialize, Default)]
struct OverridesFile {
    #[serde(default)]
    language: Vec<LanguageOverrides>,
}

#[derive(Debug, Deserialize, Default, Clone)]
struct LanguageOverrides {
    id: String,
    #[serde(default)]
    name_fields: Vec<String>,
    #[serde(default)]
    body_fields: Vec<String>,
    #[serde(default)]
    // `handler` is documentary config, not code: overrides.toml says
    // `"generic"` means tier 1 has no grammar for the language and
    // tier 3 handles it; no production code reads it (a test pins the
    // markdown entry). Kept so the TOML stays self-describing.
    #[allow(dead_code)]
    handler: Option<String>,
    #[serde(default)]
    extra_section: Vec<ExtraSection>,
}

#[derive(Debug, Deserialize, Default, Clone)]
struct ExtraSection {
    kind: String,
    #[serde(default)]
    when_value: Vec<String>,
    #[serde(default)]
    when_rhs_kind: Vec<String>,
    #[serde(default)]
    when_child_kind: Vec<String>,
    #[serde(default)]
    when_target_text: Vec<String>,
    #[serde(default)]
    name_field: Option<String>,
    #[serde(default)]
    name_child_kind: Option<String>,
    /// The node itself is the name node (its first line is the
    /// description line). For container kinds that carry no name
    /// child at all — CSS at-rule statements (`@media ... {`),
    /// whose header line is the natural description.
    #[serde(default)]
    name_self: bool,
    #[serde(default)]
    name_arg: Option<usize>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    label_by_target: HashMap<String, String>,
    #[serde(default)]
    allow_single_line: bool,
    /// Ancestor kinds that veto the rule: the rule never fires
    /// when any ancestor of the node has one of these kinds
    /// (parent-context rules: a Python assignment fires at module
    /// level and in class bodies, never inside a function/lambda;
    /// a C declaration fires at file scope, never inside a
    /// function body). Opt-in per rule; rules without it behave
    /// exactly as before.
    #[serde(default)]
    when_not_inside_kind: Vec<String>,
    /// The node must have no `body` field, or a body whose kind is
    /// not `block` (bodiless/interface methods: a single-line
    /// method WITH a block body stays a `code` leaf per item 33).
    #[serde(default)]
    when_no_body: bool,
    /// The node's source text must end with `;` (C/C++
    /// declarations). A declaration without one is tree-sitter's
    /// error recovery for a qualifier-only line (`noinline`,
    /// `static noinline_for_stack`) above a function definition:
    /// that stray node overlaps the function and must never become
    /// a section of its own.
    #[serde(default)]
    require_semicolon: bool,
}

fn overrides() -> &'static OverridesFile {
    static ONCE: OnceLock<OverridesFile> = OnceLock::new();
    ONCE.get_or_init(|| {
        toml::from_str(include_str!("overrides.toml")).unwrap_or_default()
    })
}

fn overrides_for(lang: &str) -> Option<&'static LanguageOverrides> {
    // The TSX grammar's node kinds are a superset of TypeScript's
    // (the TS kinds plus `jsx_*`), so `tsx` shares the typescript
    // override table (arrow consts, interface members, class
    // fields) rather than duplicating it in overrides.toml.
    let lang = if lang == "tsx" { "typescript" } else { lang };
    overrides().language.iter().find(|l| l.id == lang)
}

fn name_fields_for(lang: &str) -> Vec<&'static str> {
    match overrides_for(lang) {
        Some(o) if !o.name_fields.is_empty() => o.name_fields.iter().map(|s| s.as_str()).collect(),
        _ => vec!["name"],
    }
}

fn body_fields_for(lang: &str) -> Vec<&'static str> {
    match overrides_for(lang) {
        Some(o) if !o.body_fields.is_empty() => o.body_fields.iter().map(|s| s.as_str()).collect(),
        _ => vec!["body"],
    }
}

// ---------------------------------------------------------------------
// Node helpers.
// ---------------------------------------------------------------------

/// Source text of a node (lossy: tree-sitter nodes always sit on
/// UTF-8 boundaries in practice; invalid bytes are replaced).
fn node_text<'a>(node: &Node, source: &'a str) -> &'a str {
    node.utf8_text(source.as_bytes()).unwrap_or("")
}

/// 1-based inclusive end line of a node. A node whose end position
/// is at column 0 of a line ends on the previous line: tree-sitter
/// points past a trailing newline (a `#include` on line 2 ends at
/// row 2 col 0, i.e. line 2, not line 3). Same for a line comment,
/// whose token ends at the newline.
fn node_end_line(node: &Node) -> usize {
    let end = node.end_position();
    if end.column == 0 && end.row > node.start_position().row {
        end.row
    } else {
        end.row + 1
    }
}

/// True for identifier-like node kinds (`identifier`,
/// `type_identifier`, `property_identifier`, ...).
fn is_identifier_like(kind: &str) -> bool {
    kind == "identifier" || kind.ends_with("_identifier")
}

/// Find the "name node" of a node: the node whose start line the
/// description is taken from. Tries the language's `name_fields` in
/// order; a field node that is not itself identifier-like is
/// searched for its identifier (C/C++ `declarator`, Dart
/// `signature`); a `qualified_identifier` contributes its LAST
/// identifier child (`Foo::bar` is named `bar`, not `Foo`).
fn find_name_node<'a>(node: &Node<'a>, fields: &[&str], source: &str) -> Option<Node<'a>> {
    for field in fields {
        let Some(field_node) = node.child_by_field_name(field) else {
            continue;
        };
        if is_identifier_like(field_node.kind()) {
            return Some(field_node);
        }
        if let Some(inner) = field_node.child_by_field_name("name") {
            if is_identifier_like(inner.kind()) {
                return Some(inner);
            }
        }
        if let Some(found) = first_identifier_in(field_node) {
            return Some(found);
        }
        // The field node itself is still a usable name node (e.g. a
        // Rust `impl`'s `type` field holding a `generic_type`, a
        // shell `word`, an Erlang `atom`, a PHP `name` node): its
        // start line is the declaration line either way — unless it
        // is a bare keyword token, whose kind is its own text (R's
        // `name` field holds the `function` keyword: that is not a
        // name, so the next field is tried instead).
        if field_node.child_count() == 0 && field_node.kind() == node_text(&field_node, source) {
            continue;
        }
        return Some(field_node);
    }
    None
}

/// First identifier-like descendant of `node` (iterative DFS), with
/// the qualified-identifier rule (last identifier child wins).
fn first_identifier_in<'a>(node: Node<'a>) -> Option<Node<'a>> {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if n.kind() == "qualified_identifier" {
            let mut last = None;
            let mut cursor = n.walk();
            for child in n.children(&mut cursor) {
                if is_identifier_like(child.kind()) {
                    last = Some(child);
                }
            }
            if let Some(found) = last {
                return Some(found);
            }
            continue;
        }
        if is_identifier_like(n.kind()) {
            return Some(n);
        }
        let mut cursor = n.walk();
        let children: Vec<Node> = n.children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    None
}

/// Node kinds that count as a body when they appear as a direct
/// named child (besides any child whose kind contains "body" or
/// "block", and besides the `body` field itself).
const BODY_LIKE_CHILD_KINDS: &[&str] = &[
    "suite",           // Python block (also the `body` field, kept for safety)
    "object_type",     // TS type alias: `type T = { ... }`
    "class_body",      // JS/TS/Java class bodies
    "declaration_list", // Rust impl/trait bodies, C++ class bodies
    "field_declaration_list", // C struct bodies
    "enum_body",       // TS enum bodies
    "struct_type",     // Go struct types: `type T struct { ... }`
    "interface_type",  // Go interface types
    "union_type",      // TS type alias: `type T = A | B` over lines
    "intersection_type", // TS type alias: `type T = A & B` over lines
    "tuple_type",      // TS type alias: `type T = [A, B]` over lines
    "function_type",   // TS type alias: `type F = (x: T) => U` over lines
];

/// True when the node has a body-like field or contains a block:
/// a `body` field (or a per-language body field), or a direct named
/// child whose kind contains "body"/"block" or is body-like.
fn has_body_like(node: &Node, body_fields: &[&str]) -> bool {
    for field in body_fields {
        if node.child_by_field_name(field).is_some() {
            return true;
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if !child.is_named() {
            continue;
        }
        let kind = child.kind();
        if kind.contains("body") || kind.contains("block") || BODY_LIKE_CHILD_KINDS.contains(&kind) {
            return true;
        }
    }
    false
}

/// Node kinds that are never sections, even with a name and a body:
/// control-flow statements that happen to carry a name field (Java
/// enhanced-for, Dart for-elements, PHP catch clauses), and the
/// tree roots (which never have a name field anyway).
fn is_excluded_kind(kind: &str) -> bool {
    if kind == "local_function_statement" {
        return false;
    }
    // CSS at-rule statements are containers, not control flow:
    // @media/@supports/@scope/@keyframes are sections in their
    // own right (via the css override table), unlike the
    // control-flow statements the suffix rule below exists for.
    // These kind names occur only in the CSS grammar.
    if matches!(
        kind,
        "media_statement" | "supports_statement" | "scope_statement" | "keyframes_statement"
    ) {
        return false;
    }
    if kind.ends_with("_statement") {
        return true;
    }
    matches!(kind, "for_element" | "catch_clause")
}

/// Wrapper kinds: a node of one of these kinds extends the range of
/// the single section it wraps (decorators, C++ templates, `export`,
/// declaration wrappers such as `lexical_declaration`). Matched by
/// substring so new grammars' wrappers are covered too.
fn is_wrapper_kind(kind: &str) -> bool {
    // A body container (the members of a section) is never a
    // wrapper: a class/object/impl with a single method must not
    // stretch that method to the whole body. (Scala `template_body`
    // did exactly that: the lone method inherited the class range
    // L4-18 and the class doc comment.) Body containers are the
    // `_body` / `_list` kinds, Haskell `declarations`, and the
    // body-like child kinds from the selection policy.
    if kind.ends_with("_body")
        || kind.ends_with("_list")
        || kind == "declarations"
        || BODY_LIKE_CHILD_KINDS.contains(&kind)
    {
        return false;
    }
    kind.contains("decorat") || kind.contains("template") || kind.contains("export") || kind.contains("declar")
}

/// Node kinds that become synthetic wrapper parents when they sit
/// between a qualifying section and its qualifying ancestor, so the
/// structural tree is faithful (children nest under the wrapper,
/// not the grandparent). Control-flow statements and expressions,
/// object/table literals, calls, and closures. A wrapper must span
/// at least two lines: a single-line node cannot parent a
/// multi-line section, so it never serves the parentage purpose.
/// NOT included, deliberately:
/// * `assignment_expression` — the assigned function's own
///   description already carries the assignment text, and a
///   wrapper starting on the same line would duplicate it in the
///   compressed display;
/// * body containers (`block`, `statement_block`, `class_body`,
///   `declaration_list`, …) — transparent, the enclosing section
///   is the parent;
/// * `is_wrapper_kind` nodes (decorators/templates/exports) —
///   the pending-range mechanism owns them.
fn is_structural_wrapper_kind(kind: &str) -> bool {
    matches!(kind,
        // Control flow — statement forms.
        "if_statement" | "else_clause" | "elseif_clause" | "elif_clause"
        | "for_statement" | "for_in_statement" | "for_of_statement" | "foreach_statement"
        | "while_statement" | "do_statement" | "switch_statement"
        | "try_statement" | "catch_clause" | "finally_clause"
        | "with_statement" | "unless_statement" | "until_statement"
        | "select_statement"
        // Control flow — expression forms (Rust et al.).
        | "if_expression" | "match_expression" | "loop_expression"
        | "for_expression" | "while_expression" | "do_expression" | "try_expression"
        // Control flow — bare keywords (Ruby et al.).
        | "if" | "unless" | "while" | "until" | "for" | "begin" | "case"
        | "rescue_clause" | "ensure_clause"
        // Object literals / tables / composite literals / arrays.
        | "object" | "object_literal" | "table_constructor" | "struct_expression"
        | "composite_literal" | "array" | "array_literal"
        // Calls.
        | "call_expression" | "function_call" | "method_invocation"
        // Closures (function-like but not in the anonymous-fn list).
        | "closure_expression" | "lambda_expression"
    )
}

/// Display kind for a structural wrapper: the short label used in
/// outlines (`if_statement` -> `if`, `call_expression` -> `call`).
/// Falls back to [`kind_label`] for kinds not listed here.
fn wrapper_kind_label(kind: &str) -> String {
    match kind {
        "if_statement" | "if_expression" | "if" => "if".to_string(),
        "else_clause" => "else".to_string(),
        "elseif_clause" | "elif_clause" => "elseif".to_string(),
        "for_statement" | "for_expression" | "for" | "for_in_statement" | "for_of_statement"
        | "foreach_statement" => "for".to_string(),
        "while_statement" | "while_expression" | "while" => "while".to_string(),
        "do_statement" | "do_expression" => "do".to_string(),
        "switch_statement" => "switch".to_string(),
        "match_expression" => "match".to_string(),
        "loop_expression" => "loop".to_string(),
        "try_statement" | "try_expression" => "try".to_string(),
        "catch_clause" => "catch".to_string(),
        "finally_clause" => "finally".to_string(),
        "with_statement" => "with".to_string(),
        "unless_statement" | "unless" => "unless".to_string(),
        "until_statement" | "until" => "until".to_string(),
        "select_statement" => "select".to_string(),
        "begin" => "begin".to_string(),
        "case" => "case".to_string(),
        "rescue_clause" => "rescue".to_string(),
        "ensure_clause" => "ensure".to_string(),
        "object" | "object_literal" => "object".to_string(),
        "table_constructor" => "table".to_string(),
        "struct_expression" => "struct".to_string(),
        "composite_literal" => "composite".to_string(),
        "array" | "array_literal" => "array".to_string(),
        "call_expression" | "function_call" | "method_invocation" => "call".to_string(),
        "closure_expression" => "closure".to_string(),
        "lambda_expression" => "lambda".to_string(),
        other => kind_label(other),
    }
}

/// Kind label for a section: strip a declaration suffix, then map
/// the stem to the short label used in outlines (`function` -> `fn`).
fn kind_label(kind: &str) -> String {
    let mut stem = kind;
    for suffix in ["_declaration", "_definition", "_statement", "_specifier", "_item"] {
        if let Some(s) = stem.strip_suffix(suffix) {
            stem = s;
            break;
        }
    }
    let label = match stem {
        "function" | "function_expression" | "arrow_function" | "subroutine" | "local_function" | "fun" | "function_clause"
        | "fun_clause" | "bind" => "fn",
        "method" | "singleton_method" => "method",
        "class" | "abstract_class" => "class",
        "struct" => "struct",
        "enum" => "enum",
        "interface" => "interface",
        "trait" => "trait",
        "impl" => "impl",
        "module" | "internal_module" => "module",
        "mod" => "mod",
        "namespace" => "namespace",
        "package" | "package_clause" => "package",
        "type_alias" | "type_spec" | "type" | "data_type" | "newtype" | "type_synonym"
        | "type_family" => "type",
        "object" | "object_definition" => "object",
        "protocol" => "protocol",
        "constructor" | "compact_constructor" => "constructor",
        "destructor" => "destructor",
        "init" | "init_declaration" => "init",
        "record" => "record",
        "union" => "union",
        "extension" => "extension",
        "mixin" => "mixin",
        "instance" => "instance",
        "given" => "given",
        "accessor" => "accessor",
        "enum_constant" => "enum_constant",
        other => other,
    };
    label.to_string()
}

/// True for standalone comment node kinds across grammars:
/// `comment` (most), `line_comment` / `block_comment` (Rust,
/// Java), `documentation_comment` (Dart), `multiline_comment`
/// (Swift), `html_comment` / `xml_comment`. Excludes sub-parts
/// that are children of a comment node (`doc_comment` and the doc
/// markers in Rust, `comment_content` in Lua) so one comment line
/// is never collected twice.
fn is_comment_kind(kind: &str) -> bool {
    if matches!(
        kind,
        "doc_comment" | "inner_doc_comment_marker" | "outer_doc_comment_marker" | "comment_content"
    ) {
        return false;
    }
    kind == "comment" || kind.ends_with("_comment")
}

/// Node kinds that group into one synthetic `imports` section at
/// top level. Matched by kind name so new grammars are covered.
fn is_import_kind(kind: &str) -> bool {
    kind.contains("import")
        || matches!(kind, "use_declaration" | "preproc_include" | "using_directive")
}

// ---------------------------------------------------------------------
// Candidate collection (iterative DFS).
// ---------------------------------------------------------------------

/// A section found in the tree, before tree building.
struct Candidate<'a> {
    node: Node<'a>,
    /// Index of the parent candidate in the candidate list.
    parent: Option<usize>,
    kind: String,
    /// 1-based inclusive line range (wrapper-extended).
    start_line: usize,
    end_line: usize,
    /// Line the description is taken from (the name node's line).
    desc_line: usize,
    /// True for a synthetic wrapper parent (a structural node such
    /// as `if_statement` / `object` / `call_expression` that is not
    /// itself a section but parents qualifying descendants).
    is_wrapper: bool,
}

/// Data for a node that qualifies as a section (generic policy or
/// an override-table extra rule). Returns the kind label and the
/// node the description line comes from.
/// Evaluate one language's override-table extra-section rules.
/// `allow_single` selects the rules that explicitly allow single-line
/// nodes (member declarations: fields, interface methods, enum
/// variants). For those the rule match alone is the qualification,
/// since the member has no body by nature. The other rules keep the
/// existing body requirement.
fn extra_section_hit<'a>(
    node: &Node<'a>,
    lang: &str,
    body_fields: &[&str],
    source: &str,
    ancestors: &[&str],
    allow_single: bool,
) -> Option<(String, Node<'a>)> {
    let ov = overrides_for(lang)?;
    for rule in &ov.extra_section {
        if rule.kind != node.kind() || rule.allow_single_line != allow_single {
            continue;
        }
        if let Some((label, name_node)) = extra_match(node, rule, source, ancestors) {
            if allow_single {
                return Some((label, name_node));
            }
            // The matched value/rhs/child is itself the body
            // (arrow function, container, assigned function);
            // `def` calls still need their do_block.
            let body_ok = has_body_like(node, body_fields)
                || !rule.when_value.is_empty()
                || !rule.when_rhs_kind.is_empty()
                || !rule.when_child_kind.is_empty();
            if body_ok {
                return Some((label, name_node));
            }
        }
    }
    None
}

fn qualifies<'a>(
    node: &Node<'a>,
    lang: &str,
    name_fields: &[&str],
    body_fields: &[&str],
    source: &str,
    ancestors: &[&str],
) -> Option<(String, Node<'a>)> {
    let kind = node.kind();
    if !node.is_named() || is_excluded_kind(kind) {
        return None;
    }
    // Override-table extra shapes that explicitly allow single-line
    // nodes (member declarations). Evaluated before the single-line
    // policy reject: the rule itself is the qualification, and these
    // members have no body by nature. This does not touch the
    // single-line policy for functions (spec item 33).
    if let Some(hit) = extra_section_hit(node, lang, body_fields, source, ancestors, true) {
        return Some(hit);
    }
    if node.start_position().row == node.end_position().row {
        // Single-line nodes are not sections (spec policy).
        return None;
    }
    // Generic policy: name field + body-like field/block.
    if let Some(name_node) = find_name_node(node, name_fields, source) {
        if has_body_like(node, body_fields) {
            return Some((kind_label(kind), name_node));
        }
    }
    // Override-table extra shapes (multi-line).
    if let Some(hit) = extra_section_hit(node, lang, body_fields, source, ancestors, false) {
        return Some(hit);
    }
    // Anonymous functions: a multi-line node whose kind is
    // function-like and which has a body, but no name field (Lua
    // `function_definition`, JS/TS `function_expression` /
    // `arrow_function`, an anonymous `function_declaration` such as
    // `export default function() {}`). The node itself is the
    // description node. Single-line nodes never reach here (spec
    // item 33). A function that is the value of a
    // `variable_declarator` (JS/TS `const f = () => {}`) or the
    // rhs of an R assignment is already its parent's section via
    // the override table — the anonymous rule must not nest a
    // duplicate inside it, so it does not fire when the direct
    // parent is one of those.
    if matches!(
        kind,
        "function_definition" | "function_expression" | "arrow_function" | "function_declaration"
    ) && has_body_like(node, body_fields)
        && !ancestors
            .last()
            .is_some_and(|k| *k == "variable_declarator" || *k == "binary_operator")
    {
        return Some((kind_label(kind), *node));
    }
    None
}

/// Kind label for a node that is a declaration rejected ONLY by the
/// single-line policy (spec item 33): it would qualify under the
/// generic policy (name + body), an override-table extra rule, or
/// the anonymous-function rule, but starts and ends on one line.
/// Returns `None` when the node is not a declaration at all.
/// Used to record single-line declarations for identity recovery
/// (Check 1): length is a presentation criterion, not a structural
/// classification criterion, so a single-line function must stay
/// identifiable as a function in the internal representation even
/// though it is not rendered as an independent section.
fn single_line_decl_kind(
    node: &Node,
    lang: &str,
    name_fields: &[&str],
    body_fields: &[&str],
    source: &str,
    ancestors: &[&str],
) -> Option<String> {
    let kind = node.kind();
    if !node.is_named() || is_excluded_kind(kind) {
        return None;
    }
    if node.start_position().row != node.end_position().row {
        return None;
    }
    // Generic policy: name field + body-like field.
    if find_name_node(node, name_fields, source).is_some() && has_body_like(node, body_fields) {
        return Some(kind_label(kind));
    }
    // Override-table extra shapes (the multi-line body requirement
    // does not apply here — the single-line reject is what this
    // helper tests around).
    if let Some((label, _)) = extra_section_hit(node, lang, body_fields, source, ancestors, false) {
        return Some(label);
    }
    // Anonymous functions.
    if matches!(
        kind,
        "function_definition" | "function_expression" | "arrow_function" | "function_declaration"
    ) && has_body_like(node, body_fields)
        && !ancestors
            .last()
            .is_some_and(|k| *k == "variable_declarator" || *k == "binary_operator")
    {
        return Some(kind_label(kind));
    }
    None
}

/// Evaluate one override-table extra-section rule against a node.
/// Returns the label and the name node when the rule matches.
fn extra_match<'a>(node: &Node<'a>, rule: &ExtraSection, source: &str, ancestors: &[&str]) -> Option<(String, Node<'a>)> {
    // `when_not_inside_kind`: no ancestor may have one of these
    // kinds (parent-context rules).
    if !rule.when_not_inside_kind.is_empty()
        && rule.when_not_inside_kind.iter().any(|k| ancestors.contains(&k.as_str()))
    {
        return None;
    }
    // `when_no_body`: the node must have no `body` field, or a body
    // whose kind is not `block` (bodiless/interface methods).
    if rule.when_no_body {
        if let Some(body) = node.child_by_field_name("body") {
            if body.kind() == "block" {
                return None;
            }
        }
    }
    // `require_semicolon`: the node's source text must end with `;`.
    if rule.require_semicolon && !node_text(node, source).trim_end().ends_with(';') {
        return None;
    }
    // A C/C++ `declaration` that defines a struct/union/enum type
    // (`struct S { ... } s;`) is the type's section, not a variable
    // section: the type specifier child qualifies generically, and
    // the declaration's name (`s`) sits on the closing line, so its
    // description would be `} s;`. The variable stays a trailer
    // line of the type section (current behaviour). A reference to
    // an already-defined type (`struct S *p;`) has no body on the
    // specifier and still matches.
    if node.kind() == "declaration" {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.is_named()
                && matches!(child.kind(), "struct_specifier" | "union_specifier" | "enum_specifier")
                && child.child_by_field_name("body").is_some()
            {
                return None;
            }
        }
    }
    // `when_target_text`: the `target` field's text (Elixir `def`).
    if !rule.when_target_text.is_empty() {
        let target = node.child_by_field_name("target")?;
        let text = node_text(&target, source);
        if !rule.when_target_text.iter().any(|t| t == text) {
            return None;
        }
        let name_node = extra_name_node(node, rule, source)?;
        let label = rule
            .label_by_target
            .get(text)
            .cloned()
            .or_else(|| rule.label.clone())
            .unwrap_or_else(|| kind_label(node.kind()));
        return Some((label, name_node));
    }
    // `when_value`: the `value` field's kind.
    if !rule.when_value.is_empty() {
        let value = node.child_by_field_name("value")?;
        if !rule.when_value.iter().any(|k| k == value.kind()) {
            return None;
        }
    }
    // `when_rhs_kind`: the `rhs` field's kind (R assignments).
    if !rule.when_rhs_kind.is_empty() {
        let rhs = node.child_by_field_name("rhs")?;
        if !rule.when_rhs_kind.iter().any(|k| k == rhs.kind()) {
            return None;
        }
    }
    // `when_child_kind`: a direct named child of one of these kinds;
    // the label comes from that child's kind.
    let mut child_label: Option<String> = None;
    if !rule.when_child_kind.is_empty() {
        let mut cursor = node.walk();
        let mut found = false;
        for child in node.children(&mut cursor) {
            if child.is_named() && rule.when_child_kind.iter().any(|k| k == child.kind()) {
                child_label = Some(kind_label(child.kind()));
                found = true;
                break;
            }
        }
        if !found {
            return None;
        }
    }
    // Name node.
    let name_node = extra_name_node(node, rule, source)?;
    let label = rule
        .label
        .clone()
        .or(child_label)
        .unwrap_or_else(|| kind_label(node.kind()));
    Some((label, name_node))
}

/// Name node for an extra-section rule: explicit `name_field`,
/// first direct child of `name_child_kind`, the node itself
/// (`name_self`), `name_arg`-th argument, else the generic name
/// fields.
fn extra_name_node<'a>(node: &Node<'a>, rule: &ExtraSection, source: &str) -> Option<Node<'a>> {
    if rule.name_self {
        return Some(*node);
    }
    if let Some(field) = &rule.name_field {
        if let Some(n) = node.child_by_field_name(field) {
            // Guard (decision 9): only fire when the leftmost
            // identifier is a plain name. A subscript, attribute,
            // or pattern on the left (`arr[0] = 1`, `obj.attr = 2`,
            // `a, b = 1, 2`) is not a declaration of that name.
            return plain_name_node(n);
        }
    }
    if let Some(want) = &rule.name_child_kind {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.is_named() && child.kind() == want {
                return Some(child);
            }
        }
        return None;
    }
    if let Some(idx) = rule.name_arg {
        // Arguments live in an `arguments` child when present.
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.kind() == "arguments" {
                return child.named_child(idx as u32);
            }
        }
        return node.named_child(idx as u32);
    }
    find_name_node(node, &["name"], source)
}

/// The plain name inside a name-field node, if its leftmost
/// identifier is reached only through transparent declarator
/// wrappers (C `pointer` / `array` / `function` / `init` /
/// `reference` declarators, Java `variable_declarator`,
/// `qualified_identifier` — last identifier wins, mirroring
/// `first_identifier_in`). Returns `None` when the leftmost
/// identifier sits under a subscript, attribute, pattern, or any
/// other non-name shape: those are not declarations of that name.
fn plain_name_node<'a>(mut node: Node<'a>) -> Option<Node<'a>> {
    loop {
        if is_identifier_like(node.kind()) {
            return Some(node);
        }
        if node.kind() == "qualified_identifier" {
            let mut last = None;
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if is_identifier_like(child.kind()) {
                    last = Some(child);
                }
            }
            return last;
        }
        if matches!(
            node.kind(),
            "pointer_declarator"
                | "array_declarator"
                | "function_declarator"
                | "parenthesized_declarator"
                | "init_declarator"
                | "reference_declarator"
                | "variable_declarator"
        ) {
            match node.named_child(0) {
                Some(first) => node = first,
                None => return None,
            }
        } else {
            return None;
        }
    }
}

/// A collected comment node (tree-sitter `comment` nodes are
/// "extra" children, so they surface anywhere in the walk).
struct CommentNode {
    start_line: usize,
    end_line: usize,
    /// 0-based byte column where the comment starts on its first
    /// line. A comment with code before it on that line is a
    /// trailing comment: it belongs to its own line's code, not to
    /// the section below (see attach_comment step 1).
    start_col: usize,
    /// Raw source text, including markers.
    text: String,
}

/// The single section-bearing child of a wrapper node, if the
/// node wraps exactly one section (directly, or through another
/// wrapper: `export` -> `lexical_declaration` -> declarator).
/// Decorator children are skipped: a decorated definition wraps one
/// definition plus its decorators. A multi-child container such as
/// a `declaration_list` (an impl/class body holding several
/// methods) wraps no single section, so it is not a wrapper — this
/// is what keeps a method's range its own instead of its impl's.
fn wrapper_child<'a>(
    node: &Node<'a>,
    lang: &str,
    name_fields: &[&str],
    body_fields: &[&str],
    source: &str,
    ancestors: &[&str],
    depth: u32,
) -> Option<Node<'a>> {
    if depth > 16 {
        return None;
    }
    let mut found: Option<Node<'a>> = None;
    let mut cursor = node.walk();
    // The node's own children see this node as their direct parent.
    let mut child_ancestors: Vec<&str> = ancestors.to_vec();
    if node.is_named() {
        child_ancestors.push(node.kind());
    }
    for child in node.children(&mut cursor) {
        if !child.is_named() || child.kind() == "decorator" {
            continue;
        }
        if qualifies(&child, lang, name_fields, body_fields, source, &child_ancestors).is_some() {
            if found.is_some() {
                return None;
            }
            found = Some(child);
        } else if is_wrapper_kind(child.kind()) {
            if let Some(inner) =
                wrapper_child(&child, lang, name_fields, body_fields, source, &child_ancestors, depth + 1)
            {
                if found.is_some() {
                    return None;
                }
                found = Some(inner);
            }
        }
    }
    found
}

/// Walk the tree once (iterative DFS), collecting section
/// candidates, comment nodes, and top-level import nodes.
/// A single-line declaration recorded for identity recovery
/// (Check 1): a node that `qualifies()` rejects only for the
/// single-line policy (spec item 33). It is not a section, but its
/// identity is preserved as a recoverable member — the line, the
/// declaration kind label, and the parent candidate index
/// (`None` = top level, attached to the covering gap leaf instead).
struct SingleLineDecl {
    line: usize,
    kind: String,
    parent: Option<usize>,
}

struct Walk<'a> {
    candidates: Vec<Candidate<'a>>,
    comments: Vec<CommentNode>,
    /// Direct named children of the root that are import nodes.
    top_imports: Vec<(usize, usize)>,
    /// 1-based inclusive spans of triple-quoted string literals
    /// (`"""..."""` / `'''...'''`): gap filling merges every run
    /// inside one such span into a single leaf, so a module
    /// docstring is one section, not one per paragraph.
    string_spans: Vec<(usize, usize)>,
    /// Single-line declarations (see `SingleLineDecl`).
    single_line: Vec<SingleLineDecl>,
}

fn walk_tree<'a>(root: Node<'a>, lang: &str, source: &str) -> Walk<'a> {
    let name_fields = name_fields_for(lang);
    let body_fields = body_fields_for(lang);
    let mut walk = Walk { candidates: Vec::new(), comments: Vec::new(), top_imports: Vec::new(), string_spans: Vec::new(), single_line: Vec::new() };
    // Work item: node, pending wrapper range (1-based lines),
    // parent candidate index, direct child of the root, and the
    // kinds of the node's named ancestors (root-to-parent order)
    // — the parent context the override-table ancestor conditions
    // and the anonymous-function guard evaluate against.
    let mut stack: Vec<(Node<'a>, Option<(usize, usize)>, Option<usize>, bool, Vec<&'a str>)> =
        vec![(root, None, None, false, Vec::new())];
    while let Some((node, pending, parent, is_top, ancestors)) = stack.pop() {
        let kind = node.kind();
        if node.is_named() && is_comment_kind(kind) {
            walk.comments.push(CommentNode {
                start_line: node.start_position().row + 1,
                end_line: node_end_line(&node),
                start_col: node.start_position().column,
                text: node_text(&node, source).to_string(),
            });
            continue;
        }
        // Triple-quoted string spans (Python `"""..."""` /
        // `'''...'''`): only the `string` node itself counts — its
        // `string_start` / `string_content` children share the
        // "string" substring in their kind but are not literals.
        if node.is_named() && node.kind() == "string" {
            let t = node_text(&node, source).trim_start();
            if t.starts_with("\"\"\"") || t.starts_with("'''") {
                walk.string_spans.push((
                    node.start_position().row + 1,
                    node_end_line(&node),
                ));
            }
        }
        // Top-level import nodes (direct children of the root only —
        // import_spec/import_clause children of an import node share
        // its range and must not be collected separately).
        if is_top && is_import_kind(kind) && node.is_named() {
            walk.top_imports.push((
                node.start_position().row + 1,
                node_end_line(&node),
            ));
        }
        let qualified = if node != root {
            qualifies(&node, lang, &name_fields, &body_fields, source, &ancestors)
        } else {
            None
        };
        let (next_pending, next_parent) = match qualified {
            Some((label, name_node)) => {
                let mut start = node.start_position().row + 1;
                let mut end = node_end_line(&node);
                if let Some((ps, pe)) = pending {
                    start = start.min(ps);
                    end = end.max(pe);
                }
                let idx = walk.candidates.len();
                walk.candidates.push(Candidate {
                    node,
                    parent,
                    kind: label,
                    start_line: start,
                    end_line: end,
                    desc_line: name_node.start_position().row + 1,
                    is_wrapper: false,
                });
                (None, Some(idx))
            }
            None => {
                // Single-line declaration identity (Check 1): a
                // node rejected only by the single-line policy is
                // recorded with its declaration kind, so it stays
                // identifiable as a function/method/etc. in the
                // internal representation even though it is not a
                // section. It is attached as a member to its parent
                // section in `build_tree` (nested) or to the
                // covering gap leaf in `fill_top_level` (top level).
                if node != root {
                    if let Some(label) = single_line_decl_kind(
                        &node, lang, &name_fields, &body_fields, source, &ancestors,
                    ) {
                        walk.single_line.push(SingleLineDecl {
                            line: node.start_position().row + 1,
                            kind: label,
                            parent,
                        });
                    }
                }
                // Structural wrapper: a named, multi-line node of
                // a wrapper kind becomes a synthetic wrapper
                // parent, so qualifying descendants nest under it
                // instead of promoting to the grandparent (Round D:
                // JS `if` branches, object literals, callbacks).
                // The wrapper consumes any pending range (as a
                // qualifying node would) and parents the subtree.
                if node != root
                    && node.is_named()
                    && is_structural_wrapper_kind(kind)
                    && node.start_position().row != node.end_position().row
                {
                    let mut start = node.start_position().row + 1;
                    let mut end = node_end_line(&node);
                    if let Some((ps, pe)) = pending {
                        start = start.min(ps);
                        end = end.max(pe);
                    }
                    let idx = walk.candidates.len();
                    walk.candidates.push(Candidate {
                        node,
                        parent,
                        kind: wrapper_kind_label(kind),
                        start_line: start,
                        end_line: end,
                        desc_line: node.start_position().row + 1,
                        is_wrapper: true,
                    });
                    (None, Some(idx))
                } else {
                    let pending = if node != root
                        && is_wrapper_kind(kind)
                        && wrapper_child(&node, lang, &name_fields, &body_fields, source, &ancestors, 0).is_some()
                    {
                        let ws = node.start_position().row + 1;
                        let we = node_end_line(&node);
                        Some(match pending {
                            Some((ps, pe)) => (ps.min(ws), pe.max(we)),
                            None => (ws, we),
                        })
                    } else {
                        pending
                    };
                    (pending, parent)
                }
            }
        };
        // Descend (children pushed in reverse for document order).
        // Comment nodes are collected but never descended into.
        // Only the root's direct children are top-level.
        let mut child_ancestors = ancestors.clone();
        if node.is_named() {
            child_ancestors.push(kind);
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            stack.push((child, next_pending, next_parent, node == root, child_ancestors.clone()));
        }
    }
    walk
}

// ---------------------------------------------------------------------
// Comments: cleaning, attachment, docstrings.
// ---------------------------------------------------------------------

/// Clean one raw comment text into plain words: strip `//` / `/*`
/// / `<!--` markers, per-line `*` leaders (JSDoc), and `//!`/`/*!`
/// inner-doc markers. Returns the joined single-line text.
fn clean_comment_text(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        let t = t
            .strip_prefix("<!--")
            .unwrap_or(t)
            .strip_suffix("-->")
            .unwrap_or(t);
        let t = t.strip_prefix("/*").unwrap_or(t);
        let t = t.strip_suffix("*/").unwrap_or(t);
        let t = t.trim_start_matches(['/', '#', '-', ';', '%', '!', '*', ' ']);
        let t = t.trim_end_matches(['*', ' ']);
        if !t.is_empty() {
            lines.push(t.to_string());
        }
    }
    normalize_ws(&lines.join(" "))
}

/// True when the raw comment text is an inner doc comment (`//!`,
/// `/*!`, `/**!`): it documents the enclosing item, not the next one.
fn is_inner_doc(raw: &str) -> bool {
    let t = raw.trim_start();
    t.starts_with("//!") || t.starts_with("/*!") || t.starts_with("/**!")
}

/// Attach a comment to a section: the maximal run of comment nodes
/// ending immediately above the section's start line; else a
/// leading docstring (first string statement of the body); else
/// leading inner-doc comments inside the section. License-looking
/// comments never attach. Returns the first sentence (or `None`)
/// plus, when the comment came from the preceding block, the first
/// line of that block: the caller extends the section's range to
/// include its own documentation, so the comment lines are the
/// section's header lines instead of a stray gap leaf (as in tier 3).
/// Also returns the comment's origin (`Leading` for the preceding
/// block, `Body` for a docstring / inner docs) and, for `Body`, the
/// line span of the docstring / inner-doc lines themselves: the
/// origin drives header-suffix suppression in the renderers (a
/// body comment must not be repeated on the header line — it is
/// the section's own body content), and the span lets the
/// numbered renderer show those lines as body lines instead.
fn attach_comment(
    candidate: &Candidate,
    comments: &[CommentNode],
    source: &str,
    lines: &[String],
    lang: &str,
    standalone: bool,
    show_comments: bool,
) -> (Option<String>, Option<usize>, crate::model::CommentOrigin, Option<(usize, usize)>) {
    use crate::model::CommentOrigin;
    // 0. Attribute lines between a comment block and the section
    // (Rust `#[derive(...)]` / `#[cfg(...)]`: tree-sitter keeps the
    // attribute_item as a sibling of the item, so the comment block
    // ends one or more lines above the section start and the
    // attribute line itself would be orphaned as a gap leaf).
    // Skip contiguous single-line attribute lines immediately
    // above the section; the comment walk below then starts above
    // them, and if no comment is found the section range still
    // extends to the first attribute line (so `#[cfg(test)]`
    // stays with its `mod tests`). Inner attributes (`#![...]`,
    // crate-level) are excluded — they belong to the enclosing
    // module, not the item below. Multi-line attributes (one whose
    // `]` is not on the `#[` line) are not skipped: limitation,
    // see docs/archive/early-development/ASSUMPTIONS.md.
    //
    // Generalised (Round C): in C/C++ only, qualifier-only /
    // declaration-continuation lines are skipped the same way
    // (`noinline`, `static noinline_for_stack`, `static`, `inline`,
    // `extern`, `__init`, `__exit` — a conservative allowlist of
    // tokens that can only be a declaration continuation). A
    // qualifier line above a function belongs to the function, and
    // it must not block the doc comment above it from attaching
    // (P4-5: `format_decode`'s doc comment). The allowlist is
    // gated to C/C++ — the tokens are C-specific, and other
    // languages' lines that happen to read the same way (a Rust
    // `static` item is a real declaration, with a value, so it
    // never matches anyway) must not be swallowed. A line only
    // counts when EVERY whitespace-separated token is in the
    // allowlist, so a real declaration (`static int x;`) never
    // matches; bare type words (`void`, `unsigned long long`) are
    // deliberately NOT in the list — the observed parses already
    // include those lines in the function node itself.
    let mut attr_first: Option<usize> = None;
    let mut above = candidate.start_line.saturating_sub(1);
    while above >= 1 {
        let t = lines.get(above - 1).map(|l| l.trim()).unwrap_or("");
        if t.starts_with("#[") && !t.starts_with("#!") && t.contains(']') {
            attr_first = Some(above);
            above -= 1;
        } else if (lang == "c" || lang == "cpp") && is_qualifier_only_line(t) {
            attr_first = Some(above);
            above -= 1;
        } else {
            break;
        }
    }
    // Standalone comments (`--standalone-comments`): keep the
    // attribute extension above (so `#[derive(...)]` still joins
    // its item) but skip every attachment step, so the comment
    // block stays uncovered and gap filling turns it into its own
    // `comment` section. Dropped comments (`--show-comments`) are
    // handled per step below instead: no text is stored, but the
    // section's range still extends to cover the comment block as
    // header lines, so the lines stay covered without a `comment`
    // section (see `rules::verify_tree`'s partition rule).
    if standalone {
        return (None, attr_first, CommentOrigin::Leading, None);
    }
    // 1. Preceding comment block (adjacent lines, no blank gap).
    let mut block: Vec<&CommentNode> = Vec::new();
    let mut want_end = above;
    loop {
        let found = comments
            .iter()
            .filter(|c| c.end_line == want_end)
            .max_by_key(|c| c.start_line);
        match found {
            Some(c) => {
                // A trailing comment (code before it on its line)
                // belongs to its own line's code, not to the section
                // below; a code line also ends the preceding block.
                let standalone = lines
                    .get(c.start_line - 1)
                    .and_then(|l| l.get(..c.start_col))
                    .map(|p| p.trim().is_empty())
                    .unwrap_or(false);
                if !standalone {
                    break;
                }
                block.push(c);
                if c.start_line <= 1 {
                    break;
                }
                want_end = c.start_line - 1;
            }
            None => break,
        }
    }
    if !block.is_empty() {
        block.reverse();
        let joined = block.iter().map(|c| clean_comment_text(&c.text)).collect::<Vec<_>>().join(" ");
        if !show_comments {
            // No text, but cover the block as header lines — even a
            // license block, which otherwise becomes a `header`
            // section of its own.
            return (None, Some(block[0].start_line), CommentOrigin::Leading, None);
        }
        if !joined.is_empty() && !looks_like_license(&joined) {
            return (comment_block_sentence(&[joined]), Some(block[0].start_line), CommentOrigin::Leading, None);
        }
        return (None, attr_first, CommentOrigin::Leading, None);
    }
    // 2. Docstring: first statement of the body is a string literal.
    if let Some((doc, span)) = docstring_of(candidate.node, source) {
        if !show_comments {
            // No text; the docstring lines are already inside the
            // section's range, so they stay covered.
            return (None, attr_first, CommentOrigin::Body, Some(span));
        }
        if !looks_like_license(&doc) {
            return (Some(first_sentence(&doc)), attr_first, CommentOrigin::Body, Some(span));
        }
        return (None, attr_first, CommentOrigin::Body, Some(span));
    }
    // 3. Inner docs: `//!` comments at the top of the body.
    let mut inner: Vec<String> = Vec::new();
    let mut inner_span: Option<(usize, usize)> = None;
    for c in comments {
        if c.start_line > candidate.start_line
            && c.start_line <= candidate.start_line + 2
            && c.end_line <= candidate.end_line
            && is_inner_doc(&c.text)
        {
            inner.push(clean_comment_text(&c.text));
            inner_span = Some(match inner_span {
                Some((a, _)) => (a, c.end_line),
                None => (c.start_line, c.end_line),
            });
        }
    }
    if !inner.is_empty() {
        let joined = inner.join(" ");
        if !show_comments {
            // No text; the inner-doc lines are already inside the
            // section's range, so they stay covered.
            return (None, attr_first, CommentOrigin::Body, inner_span);
        }
        if !looks_like_license(&joined) {
            return (comment_block_sentence(&[joined]), attr_first, CommentOrigin::Body, inner_span);
        }
    }
    (None, attr_first, CommentOrigin::Leading, None)
}

/// True when the trimmed line consists only of C/C++ qualifier
/// tokens (`static`, `noinline`, `noinline_for_stack`, ...): a
/// declaration-continuation line, never a declaration of its own.
/// Every whitespace-separated token must be in the allowlist.
fn is_qualifier_only_line(trimmed: &str) -> bool {
    const QUALIFIERS: &[&str] = &[
        "static",
        "extern",
        "inline",
        "__inline",
        "__inline__",
        "noinline",
        "__noinline",
        "noinline_for_stack",
        "__init",
        "__exit",
    ];
    !trimmed.is_empty() && trimmed.split_whitespace().all(|t| QUALIFIERS.contains(&t))
}

/// The docstring of a section, if the first statement of its body
/// is a string literal (Python `"""..."""`, any language's leading
/// string statement). The string delimiters are stripped.
/// Returns the text plus the string node's 1-based inclusive
/// line span (the docstring lines themselves, for renderers that
/// show them as the section's body lines).
fn docstring_of(node: Node, source: &str) -> Option<(String, (usize, usize))> {
    let body = node.child_by_field_name("body")?;
    let first = body.named_child(0)?;
    // Python: `expression_statement` wrapping a `string` node.
    let stmt = if first.kind() == "expression_statement" {
        first.named_child(0)?
    } else {
        first
    };
    if !stmt.kind().contains("string") {
        return None;
    }
    let raw = node_text(&stmt, source);
    let span = (
        stmt.start_position().row + 1,
        stmt.end_position().row + 1,
    );
    Some((strip_string_delims(raw), span))
}

/// Strip one layer of string delimiters (`"""`, `'''`, `"`, `'`)
/// and trim. Multi-line content keeps its newlines (the caller
/// takes the first sentence, which normalizes whitespace).
fn strip_string_delims(raw: &str) -> String {
    let t = raw.trim();
    for q in ["\"\"\"", "'''", "\"", "'"] {
        if t.len() >= 2 * q.len() && t.starts_with(q) && t.ends_with(q) {
            return t[q.len()..t.len() - q.len()].trim().to_string();
        }
    }
    t.to_string()
}

// ---------------------------------------------------------------------
// Tree building (arena-based, iterative) + gap filling.
// ---------------------------------------------------------------------

/// Post-pass over the candidate list (document order, after
/// `walk_tree`, before `build_tree`): a line shared by two siblings
/// — the earlier sibling ends on the line the later sibling starts
/// (`}impl S {`) — belongs to the LATER sibling. The earlier
/// candidate's `end_line` shrinks by one, guarded by "no descendant
/// of the earlier candidate ends on the shared line" (else the child
/// would escape the parent); if that guard fails, the later
/// sibling's `start_line` grows by one instead, guarded
/// symmetrically by "no descendant of the later sibling starts on
/// that line". If both guards fail, the tree is left alone and the
/// existing fallback path handles it. Single-line candidates are
/// never shrunk or pushed past their own range.
fn fix_shared_closing_lines(candidates: &mut [Candidate]) {
    for i in 0..candidates.len() {
        let Some(j) = ((i + 1)..candidates.len())
            .find(|&j| candidates[j].parent == candidates[i].parent)
        else {
            continue;
        };
        let shared = candidates[i].end_line;
        if candidates[j].start_line != shared {
            continue;
        }
        let shrinkable = candidates[i].end_line > candidates[i].start_line
            && !has_descendant_ending_on(candidates, i, shared);
        if shrinkable {
            candidates[i].end_line -= 1;
        } else if candidates[j].end_line > candidates[j].start_line
            && !has_descendant_starting_on(candidates, j, shared)
        {
            candidates[j].start_line += 1;
        }
        // else: leave alone; the fallback path handles it.
    }
}

/// True when some descendant of `anc` (via parent links) ends on
/// `line`.
fn has_descendant_ending_on(candidates: &[Candidate], anc: usize, line: usize) -> bool {
    has_descendant_matching(candidates, anc, |c| c.end_line == line)
}

/// True when some descendant of `anc` starts on `line`.
fn has_descendant_starting_on(candidates: &[Candidate], anc: usize, line: usize) -> bool {
    has_descendant_matching(candidates, anc, |c| c.start_line == line)
}

fn has_descendant_matching(
    candidates: &[Candidate],
    anc: usize,
    pred: impl Fn(&Candidate) -> bool,
) -> bool {
    candidates.iter().enumerate().any(|(d, c)| {
        d != anc && pred(c) && is_descendant_of(candidates, d, anc)
    })
}

/// True when candidate `d` has `anc` in its parent chain.
fn is_descendant_of(candidates: &[Candidate], d: usize, anc: usize) -> bool {
    let mut p = candidates[d].parent;
    while let Some(x) = p {
        if x == anc {
            return true;
        }
        p = candidates[x].parent;
    }
    false
}

/// Build the nested section tree from the candidate list (which is
/// in DFS pre-order: parents precede children). Arena-based so deep
/// nesting needs no recursion.
fn build_tree(
    candidates: &[Candidate],
    comments: &[CommentNode],
    source: &str,
    lines: &[String],
    lang: &str,
    standalone_comments: bool,
    show_comments: bool,
    single_line: &[SingleLineDecl],
) -> Vec<Section> {
    struct Arena {
        section: Section,
        children: Vec<usize>,
    }
    let mut arena: Vec<Arena> = Vec::with_capacity(candidates.len());
    let mut roots: Vec<usize> = Vec::new();
    for (idx, c) in candidates.iter().enumerate() {
        let desc = lines
            .get(c.desc_line - 1)
            .map(|l| normalize_ws(l))
            .unwrap_or_default();
        let mut section = Section::new(&c.kind, &desc, c.start_line, c.end_line);
        // Precise byte span (Check 2): the node's span is the
        // authoritative source span. It survives the shared-line
        // adjustment in `fix_shared_closing_lines`, which only
        // moves line coordinates — so a consumer can recover the
        // closing delimiter that the line range excludes.
        section.start_byte = Some(c.node.start_byte());
        section.end_byte = Some(c.node.end_byte());
        // Single-line declarations nested under this section
        // (Check 1): they are not child sections, but their
        // identity is recoverable as members with their declaration
        // kind, so a future definition view can find them without
        // parsing descriptions.
        for decl in single_line.iter().filter(|d| d.parent == Some(idx)) {
            section.members.push(crate::model::Member {
                line: decl.line,
                text: lines
                    .get(decl.line - 1)
                    .map(|l| normalize_ws(l))
                    .unwrap_or_default(),
                kind: decl.kind.clone(),
            });
        }
        // A wrapper parent is synthetic scaffolding, not a
        // declaration; its children record the skipped wrapper
        // kinds (outermost first) so the promotion is visible in
        // the model and in JSON without walking the tree.
        if c.is_wrapper {
            section.synthetic = true;
        }
        // `skipped`: the kind labels of the wrapper ancestors
        // between this candidate and its nearest non-wrapper
        // ancestor (exclusive), outermost first. Parents precede
        // children in the candidate list, so the walk-up is safe.
        let mut skipped: Vec<String> = Vec::new();
        let mut up = c.parent;
        while let Some(p) = up {
            let pc = &candidates[p];
            if !pc.is_wrapper {
                break;
            }
            skipped.push(pc.kind.clone());
            up = pc.parent;
        }
        skipped.reverse();
        section.skipped = skipped;
        let (comment, range_start, origin, comment_lines) = attach_comment(c, comments, source, lines, lang, standalone_comments, show_comments);
        section.comment = comment;
        section.comment_origin = origin;
        section.comment_lines = comment_lines;
        if let Some(first) = range_start {
            section.start_line = first;
        }
        arena.push(Arena { section, children: Vec::new() });
        match c.parent {
            Some(p) => arena[p].children.push(idx),
            None => roots.push(idx),
        }
    }
    // Convert bottom-up: children always have higher arena indices
    // than their parents, so reverse order converts children first.
    let mut built: Vec<Option<Section>> = Vec::with_capacity(arena.len());
    built.resize_with(arena.len(), || None);
    for idx in (0..arena.len()).rev() {
        // Clone: sections hold only short strings here (children
        // are attached below), so this is cheap.
        let mut node = arena[idx].section.clone();
        let child_idxs = std::mem::take(&mut arena[idx].children);
        // Defensive: a missing child slot (cannot happen — arena
        // indices are assigned by construction) is skipped rather
        // than panicking the run.
        node.children = child_idxs
            .into_iter()
            .filter_map(|c| built.get_mut(c).and_then(|b| b.take()))
            .collect();
        built[idx] = Some(node);
    }
    roots.into_iter().filter_map(|r| built[r].take()).collect()
}

/// Kind of a gap leaf from its lines: `header` for a top-of-file
/// license block, `comment` for all-comment runs (or a leading
/// triple-quoted docstring), else `code`. Every gap leaf is a
/// synthetic gap (`synthetic=true, gap=true`) — not just headers.
fn gap_kind(lines: &[String], start: usize, end: usize, lang: &str, top_of_file: bool) -> (String, bool, bool) {
    // A run that is exactly one block comment (`/* ... */`,
    // `<!-- ... -->`): its inner text decides header vs comment.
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
            // Only a comment when the block ends at the run's end;
            // otherwise code follows in the same run.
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
    for line in &lines[start - 1..end] {
        if is_blank(line) {
            continue;
        }
        match strip_comment(line, markers) {
            Some(t) => texts.push(t),
            None => {
                all_comment = false;
            }
        }
    }
    let first = lines[start - 1].trim();
    let docstring_start = first.starts_with("\"\"\"") || first.starts_with("'''");
    if top_of_file && looks_like_license(&texts.join(" ")) && all_comment {
        return ("header".to_string(), true, true);
    }
    if all_comment || docstring_start {
        return ("comment".to_string(), true, true);
    }
    ("code".to_string(), true, true)
}

/// Fill top-level gaps: group consecutive import nodes into one
/// synthetic `imports` section, and cover every other uncovered
/// line with gap leaves. `sections` are the top-level sections
/// from [`build_tree`]; the result is sorted by start line.
fn fill_top_level(
    mut sections: Vec<Section>,
    top_imports: &[(usize, usize)],
    lines: &[String],
    lang: &str,
    standalone_comments: bool,
    show_comments: bool,
    comments: &[CommentNode],
    string_spans: &[(usize, usize)],
    single_line: &std::collections::HashMap<usize, String>,
) -> Vec<Section> {
    let total = lines.len();
    if total == 0 {
        return sections;
    }
    // Group consecutive import nodes (separated only by blank or
    // comment lines — i.e. no other top-level item between them).
    // Import nodes are direct root children in document order.
    let mut import_groups: Vec<(usize, usize)> = Vec::new();
    for &(s, e) in top_imports {
        match import_groups.last_mut() {
            Some(last) if s > last.1 && lines.get(last.1..s - 1).map(|between| {
                between.iter().all(|l| is_blank(l) || crate::rules::is_comment_line(l, lang))
            }).unwrap_or(false) => {
                last.1 = e;
            }
            _ => import_groups.push((s, e)),
        }
    }
    for (s, e) in &import_groups {
        let desc = lines
            .get(*s - 1)
            .map(|l| normalize_ws(l))
            .unwrap_or_default();
        let mut section = Section::new("imports", &desc, *s, *e);
        section.synthetic = true;
        // Members: one entry per import node in the group, so the
        // grouped imports are recoverable beyond the group's first
        // line (Round C).
        section.members = top_imports
            .iter()
            .filter(|(is, _)| *is >= *s && *is <= *e)
            .map(|(is, _)| crate::model::Member {
                line: *is,
                text: lines
                    .get(*is - 1)
                    .map(|l| normalize_ws(l))
                    .unwrap_or_default(),
                kind: "import".to_string(),
            })
            .collect();
        sections.push(section);
    }
    sections.sort_by_key(|s| s.start_line);
    // Gap leaves for uncovered line spans.
    let mut out: Vec<Section> = Vec::new();
    let mut cursor = 1usize;
    for mut s in sections {
        if s.start_line > cursor {
            if !show_comments && !gap_has_code(lines, cursor, s.start_line - 1, lang, comments) {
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
                let (leaves, delim) = gap_leaves(lines, cursor, s.start_line - 1, lang, standalone_comments, show_comments, comments, string_spans, single_line);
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
        if !show_comments && !gap_has_code(lines, cursor, total, lang, comments) {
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
                let (leaves, delim) = gap_leaves(lines, cursor, total, lang, standalone_comments, true, comments, string_spans, single_line);
                if let Some((ds, de)) = delim {
                    // A delimiter-only gap cannot reach this branch
                    // (a delimiter line is a code line), but stay
                    // total anyway: keep one leaf for the span (see
                    // the trailing-gap note below — a trailing
                    // delimiter is never the last section's trailer).
                    out.push(gap_leaf(lines, ds, de, lang, comments, true, single_line));
                }
                out.extend(leaves);
            }
        } else {
            let (leaves, delim) = gap_leaves(lines, cursor, total, lang, standalone_comments, show_comments, comments, string_spans, single_line);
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
                out.push(gap_leaf(lines, ds, de, lang, comments, true, single_line));
            }
            out.extend(leaves);
        }
    }
    out
}

/// Gap leaves for an uncovered line span: maximal runs of
/// consecutive non-blank lines (blank lines stay uncovered — the
/// partition rule allows blank lines to be covered at most once).
/// With standalone comments on, a run is split at comment/code
/// boundaries so comment-only lines form their own `comment`
/// leaves instead of being swallowed into a neighbouring `code`
/// leaf (e.g. a doc comment directly above a declaration, with
/// uncovered code directly above the comment). With comments dropped,
/// a run is split the same way but each comment sub-run is folded
/// into the adjacent code leaf (its range extends over the comment
/// lines), so no comment text appears and every line stays
/// covered. The caller guarantees the gap holds at least one code
/// line (see `fill_top_level`), so every comment sub-run finds a
/// code leaf to fold into.
///
/// Two run-level rules apply before that split, in both modes:
/// * a run starting inside a triple-quoted string span merges
///   every run inside that span into one leaf (a module docstring
///   is one leaf, not one per paragraph);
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
    standalone: bool,
    show_comments: bool,
    comments: &[CommentNode],
    string_spans: &[(usize, usize)],
    single_line: &std::collections::HashMap<usize, String>,
) -> (Vec<Section>, Option<(usize, usize)>) {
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
        // triple-quoted string span — merge every run inside that
        // span (across blank lines) into a single leaf.
        if let Some((_, se)) = crate::rules::span_containing(string_spans, i) {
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
            out.push(gap_leaf(lines, leaf_start, leaf_end, lang, comments, show_comments, single_line));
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
                let is_c = gap_comment_line(k, lines, lang, comments);
                let mut m = k + 1;
                while m < j && gap_comment_line(m, lines, lang, comments) == is_c {
                    m += 1;
                }
                out.push(gap_leaf(lines, k, m - 1, lang, comments, true, single_line));
                k = m;
            }
        } else if !show_comments {
            // Split into comment/code sub-runs; fold each comment
            // sub-run into the adjacent code leaf.
            let mut k = i;
            while k < j {
                let is_c = gap_comment_line(k, lines, lang, comments);
                let mut m = k + 1;
                while m < j && gap_comment_line(m, lines, lang, comments) == is_c {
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
                    out.push(gap_leaf(lines, leaf_start, m - 1, lang, comments, false, single_line));
                }
                k = m;
            }
        } else {
            out.push(gap_leaf(lines, i, j - 1, lang, comments, true, single_line));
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
/// `fill_top_level` in comments-dropped mode to decide whether a gap
/// can be folded into a neighbouring section instead of getting
/// gap leaves.
fn gap_has_code(lines: &[String], start: usize, end: usize, lang: &str, comments: &[CommentNode]) -> bool {
    (start..=end).any(|n| !is_blank(&lines[n - 1]) && !gap_comment_line(n, lines, lang, comments))
}

/// One gap leaf for a line span: a maximal non-blank run, or one
/// comment/code sub-run of it in standalone mode.
fn gap_leaf(lines: &[String], start: usize, end: usize, lang: &str, comments: &[CommentNode], show_comments: bool, single_line: &std::collections::HashMap<usize, String>) -> Section {
    let top_of_file = start == 1;
    let (kind, synthetic, gap) = gap_kind(lines, start, end, lang, top_of_file);
    // A shebang line never describes a section (P1 rule); use
    // the next line of the run for the description instead. In
    // comments-dropped mode: the description must also come from a code
    // line, never a folded-in comment line.
    let desc_line = (start..=end).find(|&n| {
        !is_blank(&lines[n - 1])
            && !lines[n - 1].trim_start().starts_with("#!")
            && (show_comments || !gap_comment_line(n, lines, lang, comments))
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
    // with kind "comment". A line that is a recorded single-line
    // declaration (Check 1) carries its declaration kind instead
    // of the gap kind, so the declaration stays identifiable as a
    // function/method/etc. without parsing the description.
    section.members = (start..=end)
        .filter(|&n| {
            !is_blank(&lines[n - 1])
                && !lines[n - 1].trim_start().starts_with("#!")
                && (show_comments || !gap_comment_line(n, lines, lang, comments))
        })
        .map(|n| crate::model::Member {
            line: n,
            text: normalize_ws(&lines[n - 1]),
            kind: if gap_comment_line(n, lines, lang, comments) {
                "comment".to_string()
            } else if let Some(decl_kind) = single_line.get(&n) {
                decl_kind.clone()
            } else {
                kind.clone()
            },
        })
        .collect();
    section
}

/// True when line `n` (1-based) is entirely a comment: a line
/// comment (or one-line block comment) for the language, or a line
/// of a multi-line block comment collected by the walk (an interior
/// line, or an opener/closer line with no code on it — judged from
/// the comment node's own text, so a code line carrying a trailing
/// comment is not comment-only).
fn gap_comment_line(n: usize, lines: &[String], lang: &str, comments: &[CommentNode]) -> bool {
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
    comments.iter().any(|c| {
        if n < c.start_line || n > c.end_line {
            return false;
        }
        if n > c.start_line && n < c.end_line {
            return true;
        }
        if n == c.start_line {
            // Opener line: the line must start with the comment.
            let first = c.text.lines().next().unwrap_or("").trim();
            return !first.is_empty() && t.starts_with(first);
        }
        // Closer line: the line must be exactly the comment's tail
        // (a code line that merely ends with the closer is not
        // comment-only).
        let last = c.text.lines().last().unwrap_or("").trim();
        !last.is_empty() && t == last
    })
}

/// Merge adjacent sections of one Haskell binding into a single
/// section (P4-6). In Haskell a binding is a signature followed by
/// any number of equations (`function` / `bind` nodes) sharing one
/// name, and only the multi-line equations qualify as candidates —
/// the signature and the single-line equations are gap leaves.
/// Without this pass `quicksort` splits in two: a `code` leaf for
/// the signature + single-line clauses, and an `fn` section for
/// the multi-line clause. The pass runs on sections (after gap
/// filling, before post-processing), at every level: two adjacent
/// `fn` sections with the same binding name merge, and a `code`
/// gap leaf whose every declaration-like line belongs to the
/// neighbouring `fn` section's binding is absorbed into it
/// (extending its start or end). A gap leaf is held for the
/// following section when it does not match the preceding one, so
/// a signature separated from its clauses by a blank line still
/// joins them. Lines that are blank or Haskell comments (`--`,
/// `{-`) never veto an absorption, but a leaf with no
/// declaration-like line at all is never absorbed. Gated to
/// Haskell by the caller: Erlang keeps one section per
/// `function_clause`, and no other language has this
/// signature-plus-equations shape.
fn merge_haskell_binds(sections: &mut Vec<Section>, lines: &[String]) {
    merge_haskell_binds_level(sections, lines);
    for s in sections.iter_mut() {
        merge_haskell_binds(&mut s.children, lines);
    }
}

fn merge_haskell_binds_level(sections: &mut Vec<Section>, lines: &[String]) {
    let mut out: Vec<Section> = Vec::with_capacity(sections.len());
    // Gap leaves held for the following section (in order).
    let mut pending: Vec<Section> = Vec::new();
    for mut s in std::mem::take(sections) {
        if s.gap && s.kind == "code" {
            // Absorb into the preceding `fn` section when its lines
            // belong to that binding — but never across a held leaf
            // (that would extend the section past the held leaf's
            // lines and overlap it once it is emitted).
            if pending.is_empty() {
                if let Some(prev) = out.last_mut() {
                    if prev.kind == "fn" {
                        if let Some(name) = bind_name(prev) {
                            if leaf_belongs_to(&s, &name, lines) {
                                prev.end_line = s.end_line;
                                continue;
                            }
                        }
                    }
                }
            }
            pending.push(s);
            continue;
        }
        if s.kind == "fn" {
            if let Some(name) = bind_name(&s) {
                // Absorb held leaves whose lines belong to this
                // binding (in order); the rest stay as leaves
                // before it.
                let mut kept: Vec<Section> = Vec::new();
                for p in pending.drain(..) {
                    if leaf_belongs_to(&p, &name, lines) {
                        s.start_line = s.start_line.min(p.start_line);
                    } else {
                        kept.push(p);
                    }
                }
                out.extend(kept);
                // Merge with the preceding `fn` section of the same
                // binding (its children move along).
                if let Some(prev) = out.last_mut() {
                    if prev.kind == "fn" && bind_name(prev).as_deref() == Some(name.as_str()) {
                        prev.end_line = s.end_line;
                        prev.children.append(&mut s.children);
                        continue;
                    }
                }
            } else {
                out.extend(pending.drain(..));
            }
        } else {
            out.extend(pending.drain(..));
        }
        out.push(s);
    }
    out.extend(pending.drain(..));
    *sections = out;
}

/// The binding name of an `fn` section: the first
/// whitespace-delimited token of its description (the declaration
/// line, e.g. `quicksort (x:xs) =` -> `quicksort`). `None` when
/// the description is empty.
fn bind_name(section: &Section) -> Option<String> {
    section
        .description
        .split_whitespace()
        .next()
        .map(|t| t.to_string())
}

/// True when every declaration-like line of a gap leaf belongs to
/// the binding `name`: each non-blank, non-comment line's first
/// token is `name`, and at least one such line exists.
fn leaf_belongs_to(leaf: &Section, name: &str, lines: &[String]) -> bool {
    let mut any = false;
    for n in leaf.start_line..=leaf.end_line {
        let t = lines.get(n - 1).map(|l| l.trim()).unwrap_or("");
        if t.is_empty() || t.starts_with("--") || t.starts_with("{-") {
            continue;
        }
        any = true;
        if t.split_whitespace().next() != Some(name) {
            return false;
        }
    }
    any
}

// ---------------------------------------------------------------------
// Entry point.
// ---------------------------------------------------------------------

/// Outline a file with the tree-sitter tier. Falls back to the
/// generic tier (tier 3) when the parse times out, the error share
/// is above the threshold, or the grammar yields zero sections —
/// never an empty outline for a non-empty file, never a hang.
pub fn outline_treesitter(source: &str, opts: &Tier1Options) -> Tier1Outcome {
    let lines = crate::timing::span("t1-normalize", || normalize_lines(source));
    let fallback = |reason: &'static str, error_lines: usize| -> Tier1Outcome {
        let t3 = crate::tier3::outline_generic(
            source,
            &crate::tier3::Tier3Options {
                lang: opts.lang.clone(),
                max_section_lines: opts.max_section_lines,
                merge_run_min: opts.merge_run_min,
                show_comments: opts.show_comments,
            },
        );
        Tier1Outcome {
            sections: t3.sections,
            splits: t3.splits,
            merges: t3.merges,
            tier: Tier::Generic,
            error_region_lines: error_lines,
            fallback: true,
            fallback_reason: Some(reason),
        }
    };
    if lines.iter().all(|l| is_blank(l)) {
        return Tier1Outcome {
            sections: Vec::new(),
            splits: 0,
            merges: 0,
            tier: Tier::Treesitter,
            error_region_lines: 0,
            fallback: false,
            fallback_reason: None,
        };
    }
    let Some(tree) = crate::timing::span("t1-parse", || {
        parse_source(&opts.lang, source, opts.parse_timeout_micros)
    }) else {
        return fallback("parse-timeout-or-no-grammar", 0);
    };
    let err_lines = crate::timing::span("t1-health", || error_region_lines(&tree, lines.len()));
    let share = err_lines as f64 / lines.len() as f64;
    if share > opts.error_share_fallback {
        return fallback("error-share", err_lines);
    }
    let mut walk = crate::timing::span("t1-walk", || walk_tree(tree.root_node(), &opts.lang, source));
    if walk.candidates.is_empty() {
        return fallback("no-sections", err_lines);
    }
    // A line shared by two siblings belongs to the later sibling
    // (see `fix_shared_closing_lines`); without this, `}impl S {`
    // yields overlapping siblings and fails verification.
    fix_shared_closing_lines(&mut walk.candidates);
    // Single-line declaration identity (Check 1): line -> kind label,
    // for gap leaves (top level) and parent-section members (nested).
    let single_line_map: std::collections::HashMap<usize, String> = walk
        .single_line
        .iter()
        .map(|d| (d.line, d.kind.clone()))
        .collect();
    let mut sections = crate::timing::span("t1-build", || {
        let mut sections = build_tree(&walk.candidates, &walk.comments, source, &lines, &opts.lang, opts.standalone_comments, opts.show_comments, &walk.single_line);
        sections = fill_top_level(sections, &walk.top_imports, &lines, &opts.lang, opts.standalone_comments, opts.show_comments, &walk.comments, &walk.string_spans, &single_line_map);
        sections
    });
    // Haskell: adjacent clauses of one binding are a single section
    // (P4-6); see `merge_haskell_binds`. Runs before post-processing
    // so the merged sections are still subject to split caps.
    if opts.lang == "haskell" {
        merge_haskell_binds(&mut sections, &lines);
    }
    let counts = crate::timing::span("t1-postprocess", || {
        let counts = postprocess(&mut sections, &lines, opts.max_section_lines, opts.merge_run_min, opts.standalone_comments);
        counts
    });
    Tier1Outcome {
        sections,
        splits: counts.splits,
        merges: counts.merges,
        tier: Tier::Treesitter,
        error_region_lines: err_lines,
        fallback: false,
        fallback_reason: None,
    }
}

/// Outline a Rust file. P0 stub kept for API compatibility; the
/// real entry point is [`outline_treesitter`].
pub fn outline_rust(_source: &str) -> Vec<crate::model::Section> {
    Vec::new()
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{count_all, flatten};
    use crate::rules::verify_tree;

    fn opts(lang: &str) -> Tier1Options {
        // Tests here exercise the comment machinery (attachment,
        // standalone sections, doc comments), so they opt into
        // comments; the drop-by-default is covered by
        // comments_dropped_by_default_and_restored_by_show_comments.
        Tier1Options { lang: lang.to_string(), show_comments: true, ..Tier1Options::default() }
    }

    fn fixture(lang: &str, file: &str) -> String {
        let path = format!("{}/fixtures/{lang}/{file}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("fixture must exist: {path}"))
    }

    fn outline_fixture(lang: &str, file: &str) -> Tier1Outcome {
        let src = fixture(lang, file);
        outline_treesitter(&src, &opts(lang))
    }

    fn check_ok(outcome: &Tier1Outcome, source: &str) {
        let lines = normalize_lines(source);
        assert!(
            verify_tree(&outcome.sections, lines.len(), &lines).is_ok(),
            "partition/range violation: {:?}",
            verify_tree(&outcome.sections, lines.len(), &lines)
        );
    }

    fn section_kinds(sections: &[Section]) -> Vec<String> {
        let mut flat = Vec::new();
        flatten(sections, &mut flat);
        flat.iter().map(|s| s.kind.clone()).collect()
    }

    // -----------------------------------------------------------------
    // Grammar smoke tests: one per grammar (parse fixture, root kind,
    // zero ERROR nodes, expected named nodes present).
    // -----------------------------------------------------------------

    /// (lang, fixture file, root kind, expected named node kinds)
    const SMOKE: &[(&str, &str, &str, &[&str])] = &[
        ("rust", "sample.rs", "source_file", &["use_declaration", "struct_item", "impl_item", "function_item", "trait_item", "mod_item"]),
        ("python", "sample.py", "module", &["function_definition", "class_definition", "decorated_definition"]),
        ("javascript", "sample.js", "program", &["import_statement", "class_declaration", "method_definition", "function_declaration", "variable_declarator", "export_statement"]),
        ("typescript", "sample.ts", "program", &["import_statement", "interface_declaration", "type_alias_declaration", "enum_declaration", "class_declaration", "variable_declarator"]),
        ("tsx", "sample.tsx", "program", &["import_statement", "interface_declaration", "function_declaration", "variable_declarator", "jsx_element", "jsx_self_closing_element"]),
        ("go", "sample.go", "source_file", &["package_clause", "import_declaration", "type_declaration", "function_declaration", "method_declaration"]),
        ("c", "sample.c", "translation_unit", &["preproc_include", "struct_specifier", "function_definition"]),
        ("cpp", "sample.cpp", "translation_unit", &["preproc_include", "namespace_definition", "class_specifier", "function_definition", "template_declaration"]),
        ("java", "sample.java", "program", &["import_declaration", "class_declaration", "method_declaration", "constructor_declaration"]),
        ("csharp", "sample.cs", "compilation_unit", &["using_directive", "namespace_declaration", "class_declaration", "method_declaration", "constructor_declaration"]),
        ("ruby", "sample.rb", "program", &["class", "method", "module", "singleton_method"]),
        ("php", "sample.php", "program", &["function_definition", "class_declaration", "method_declaration", "namespace_definition"]),
        ("swift", "sample.swift", "source_file", &["function_declaration", "class_declaration", "init_declaration"]),
        ("scala", "sample.scala", "compilation_unit", &["package_clause", "class_definition", "function_definition", "object_definition"]),
        ("haskell", "sample.hs", "haskell", &["data_type", "bind", "signature"]),
        ("lua", "sample.lua", "chunk", &["function_declaration", "variable_declaration"]),
        ("r", "sample.R", "program", &["binary_operator", "function_definition"]),
        ("shell", "sample.sh", "program", &["function_definition"]),
        ("zig", "sample.zig", "source_file", &["variable_declaration", "function_declaration", "test_declaration"]),
        ("dart", "sample.dart", "source_file", &["class_declaration", "method_declaration", "function_declaration"]),
        ("elixir", "sample.ex", "source", &["call"]),
        ("erlang", "sample.erl", "source_file", &["function_clause", "module_attribute"]),
        ("css", "sample.css", "stylesheet", &["rule_set", "media_statement", "keyframes_statement", "keyframe_block", "declaration"]),
        ("html", "sample.html", "document", &["element", "script_element", "style_element", "start_tag", "raw_text"]),
    ];

    #[test]
    fn grammar_smoke_tests() {
        for (lang, file, root_kind, kinds) in SMOKE {
            let src = fixture(lang, file);
            let tree = parse_source(lang, &src, DEFAULT_PARSE_TIMEOUT_MICROS)
                .unwrap_or_else(|| panic!("{lang}: parser must load"));
            let root = tree.root_node();
            assert_eq!(root.kind(), *root_kind, "{lang} root kind");
            assert!(!root.has_error(), "{lang} fixture must parse without ERROR nodes");
            assert!(count_named_nodes(&tree) > 10, "{lang}: too few named nodes");
            for kind in *kinds {
                assert!(contains_named_kind(&tree, kind), "{lang}: missing node kind {kind}");
            }
        }
    }

    #[test]
    fn rust_grammar_parses_fixture() {
        let src = fixture("rust", "sample.rs");
        let tree = parse_rust(&src).expect("parser + language must load");
        let root = tree.root_node();
        assert_eq!(root.kind(), "source_file");
        assert!(!root.has_error(), "fixture must parse without ERROR nodes");
        assert_eq!(root.start_position().row, 0);
    }

    #[test]
    fn rust_grammar_finds_expected_nodes() {
        let src = fixture("rust", "sample.rs");
        let tree = parse_rust(&src).expect("parser + language must load");
        let named = count_named_nodes(&tree);
        assert!(named > 30, "expected >30 named nodes, got {named}");
        for kind in ["use_declaration", "struct_item", "impl_item", "function_item"] {
            assert!(contains_named_kind(&tree, kind), "missing node kind {kind}");
        }
    }

    #[test]
    fn rust_grammar_never_crashes_on_garbage() {
        // tree-sitter must not panic on arbitrary input, including empty.
        for src in ["", "fn (", "}}}}", "\u{0}binary\u{ff}"] {
            let tree = parse_rust(src).expect("parser must load even for garbage input");
            assert_eq!(tree.root_node().kind(), "source_file");
        }
    }

    #[test]
    fn overrides_table_parses() {
        let o = overrides_for("rust").expect("rust overrides must exist");
        assert_eq!(o.name_fields, vec!["name", "type"]);
        let elixir = overrides_for("elixir").expect("elixir overrides must exist");
        assert_eq!(elixir.extra_section.len(), 1);
        assert_eq!(elixir.extra_section[0].kind, "call");
        let js = overrides_for("javascript").expect("js overrides must exist");
        assert_eq!(js.extra_section[0].when_value, vec!["arrow_function", "function_expression"]);
        assert!(overrides_for("klingon").is_none());
        assert_eq!(overrides_for("markdown").unwrap().handler.as_deref(), Some("generic"));
    }

    // -----------------------------------------------------------------
    // Tier-1 outlines: invariants on every fixture.
    // -----------------------------------------------------------------

    #[test]
    fn tier1_outlines_satisfy_partition_and_ranges() {
        for (lang, file, _, _) in SMOKE {
            let src = fixture(lang, file);
            let outcome = outline_treesitter(&src, &opts(lang));
            assert!(!outcome.fallback, "{lang}: fixture must not fall back (reason: {:?})", outcome.fallback_reason);
            assert_eq!(outcome.tier, Tier::Treesitter, "{lang}");
            assert!(!outcome.sections.is_empty(), "{lang}: empty outline");
            check_ok(&outcome, &src);
            assert_eq!(outcome.error_region_lines, 0, "{lang}: fixture must have no error lines");
        }
    }

    #[test]
    fn html_fixture_nests_elements_and_contains_script() {
        // HTML via tree-sitter-html: elements nest by tag
        // structure; the <script> body is one raw_text node, so
        // its function never leaks out as a top-level section.
        let o = outline_fixture("html", "sample.html");
        assert!(!o.fallback, "html fixture must not fall back (reason: {:?})", o.fallback_reason);
        assert_eq!(o.tier, Tier::Treesitter);
        let kinds = section_kinds(&o.sections);
        for k in ["element", "script", "style"] {
            assert!(kinds.contains(&k.to_string()), "html {k}: {kinds:?}");
        }
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let html = flat.iter().find(|s| s.description.starts_with("<html")).expect("html element");
        assert_eq!(html.children.len(), 2, "head + body: {:?}", html.children);
        assert!(
            !flat.iter().any(|s| s.description.contains("function total")),
            "script contents must not surface as sections: {kinds:?}"
        );
        check_ok(&o, &fixture("html", "sample.html"));
    }

    #[test]
    fn css_fixture_nests_media_keyframes_and_nested_rules() {
        // CSS via tree-sitter-css: rules are sections, @media
        // children nest under it (not flat siblings), @keyframes
        // holds its from/to blocks, a nested rule nests under its
        // parent rule, and @font-face is an at_rule section.
        let o = outline_fixture("css", "sample.css");
        assert!(!o.fallback, "css fixture must not fall back (reason: {:?})", o.fallback_reason);
        assert_eq!(o.tier, Tier::Treesitter);
        let kinds = section_kinds(&o.sections);
        for k in ["rule", "media", "keyframes", "keyframe", "at_rule"] {
            assert!(kinds.contains(&k.to_string()), "css {k}: {kinds:?}");
        }
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let media = flat.iter().find(|s| s.kind == "media").expect("media section");
        assert_eq!(media.children.len(), 1, "media holds its rule: {:?}", media.children);
        let keyframes = flat.iter().find(|s| s.kind == "keyframes").expect("keyframes section");
        assert_eq!(keyframes.children.len(), 2, "from + to blocks: {:?}", keyframes.children);
        let card = flat
            .iter()
            .find(|s| s.kind == "rule" && s.description == ".card {")
            .expect("card rule");
        assert_eq!(card.children.len(), 1, "nested .title rule: {:?}", card.children);
        check_ok(&o, &fixture("css", "sample.css"));
    }

    #[test]
    fn tsx_fixture_outlines_components_without_fallback() {
        // TSX parses under LANGUAGE_TSX: no health-check fallback,
        // the props interface and both components are sections, and
        // JSX elements stay body lines of their component (they do
        // not become sections of their own).
        let o = outline_fixture("tsx", "sample.tsx");
        assert!(!o.fallback, "tsx fixture must not fall back (reason: {:?})", o.fallback_reason);
        assert_eq!(o.tier, Tier::Treesitter);
        let kinds = section_kinds(&o.sections);
        assert!(kinds.contains(&"interface".to_string()), "tsx interface: {kinds:?}");
        assert_eq!(kinds.iter().filter(|k| *k == "fn").count(), 2, "tsx components: {kinds:?}");
        check_ok(&o, &fixture("tsx", "sample.tsx"));
    }

    #[test]
    fn tier1_finds_the_expected_sections() {
        // Rust: use -> imports, struct, impl (with 2 methods), main,
        // trait, impl trait, mod (with fn double).
        let o = outline_fixture("rust", "sample.rs");
        let kinds = section_kinds(&o.sections);
        assert!(kinds.contains(&"imports".to_string()), "rust imports: {kinds:?}");
        assert!(kinds.contains(&"struct".to_string()), "rust struct: {kinds:?}");
        assert_eq!(kinds.iter().filter(|k| *k == "impl").count(), 2, "rust impls: {kinds:?}");
        assert!(kinds.contains(&"trait".to_string()), "rust trait: {kinds:?}");
        assert!(kinds.contains(&"mod".to_string()), "rust mod: {kinds:?}");
        // Methods nest under their impl.
        let impls: Vec<&Section> = {
            let mut f = Vec::new();
            flatten(&o.sections, &mut f);
            f.into_iter().filter(|s| s.kind == "impl").collect()
        };
        assert_eq!(impls[0].children.len(), 2, "impl Parser has 2 methods");
        assert_eq!(impls[0].children[0].description, "pub fn new(src: String) -> Self {");
        // Python: decorated fn + decorated class are sections with
        // the decorator inside the range.
        let o = outline_fixture("python", "sample.py");
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let greet = flat.iter().find(|s| s.description == "def greet(name):").expect("greet");
        assert_eq!(greet.start_line, 52, "decorator line included in range");
        assert_eq!(greet.kind, "fn");
        let greeter = flat.iter().find(|s| s.description == "class Greeter:").expect("greeter");
        assert_eq!(greeter.start_line, 58, "decorator line included in range");
        assert_eq!(greeter.kind, "class");
        assert_eq!(greeter.children.len(), 1, "Greeter has __init__");
        // Go: methods are `method`, plain funcs are `fn`, the struct
        // type is a `type` section.
        let o = outline_fixture("go", "sample.go");
        let kinds = section_kinds(&o.sections);
        assert!(kinds.contains(&"method".to_string()), "go method: {kinds:?}");
        assert!(kinds.contains(&"type".to_string()), "go type: {kinds:?}");
        // JS: arrow const is `fn`, export wrapper included.
        let o = outline_fixture("javascript", "sample.js");
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let dbl = flat.iter().find(|s| s.description.starts_with("const double")).expect("double");
        assert_eq!(dbl.kind, "fn");
        assert_eq!(dbl.start_line, 28, "comment line included in range");
        let main = flat.iter().find(|s| s.description == "export function main() {").expect("main");
        assert_eq!(main.kind, "fn");
        // TS: interface, type alias, enum.
        let o = outline_fixture("typescript", "sample.ts");
        let kinds = section_kinds(&o.sections);
        for k in ["interface", "type", "enum", "class", "fn"] {
            assert!(kinds.contains(&k.to_string()), "ts {k}: {kinds:?}");
        }
        // C++: namespace contains the class; template fn is a section.
        let o = outline_fixture("cpp", "sample.cpp");
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let ns = flat.iter().find(|s| s.kind == "namespace").expect("namespace");
        assert_eq!(ns.description, "namespace sample {");
        assert!(ns.children.iter().any(|c| c.kind == "class"), "class inside namespace");
        assert!(flat.iter().any(|s| s.description.starts_with("T doubled(T value)")), "template fn: {kinds:?}");
        // Zig: struct container, test block, plain fn.
        let o = outline_fixture("zig", "sample.zig");
        let kinds = section_kinds(&o.sections);
        assert!(kinds.contains(&"struct".to_string()), "zig struct: {kinds:?}");
        assert!(kinds.contains(&"test".to_string()), "zig test: {kinds:?}");
        // Elixir: modules contain defs.
        let o = outline_fixture("elixir", "sample.ex");
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let modules: Vec<&&Section> = flat.iter().filter(|s| s.kind == "module").collect();
        assert_eq!(modules.len(), 2, "elixir modules");
        assert_eq!(modules[0].children.len(), 2, "Parser has new + next_token");
        // Erlang: one section per clause (next_token has two).
        let o = outline_fixture("erlang", "sample.erl");
        let kinds = section_kinds(&o.sections);
        assert_eq!(kinds.iter().filter(|k| *k == "fn").count(), 4, "erlang fns: {kinds:?}");
        // R: assignments of functions are `fn`.
        let o = outline_fixture("r", "sample.R");
        let kinds = section_kinds(&o.sections);
        assert_eq!(kinds.iter().filter(|k| *k == "fn").count(), 3, "R fns: {kinds:?}");
        // Haskell: data type + two multi-line bindings.
        let o = outline_fixture("haskell", "sample.hs");
        let kinds = section_kinds(&o.sections);
        assert!(kinds.contains(&"type".to_string()), "haskell type: {kinds:?}");
        assert_eq!(kinds.iter().filter(|k| *k == "fn").count(), 2, "haskell fns: {kinds:?}");
    }

    // -----------------------------------------------------------------
    // Comment attachment, including the exceptions.
    // -----------------------------------------------------------------

    #[test]
    fn comment_attachment_exceptions() {
        // Python docstrings attach (class + method + decorated fn).
        let o = outline_fixture("python", "sample.py");
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let parser = flat.iter().find(|s| s.description == "class Parser:").expect("class");
        assert_eq!(parser.comment.as_deref(), Some("A tiny parser state holder."));
        let next = flat.iter().find(|s| s.description == "def next_token(self):").expect("next");
        assert_eq!(next.comment.as_deref(), Some("Return the next token, or None at end of input."));
        let greet = flat.iter().find(|s| s.description == "def greet(name):").expect("greet");
        assert_eq!(greet.comment.as_deref(), Some("Greet somebody by name."));
        // Rust `//!` inner docs: file-leading attaches to the first
        // item; body-leading attaches when nothing precedes it.
        let src = "//! Module docs for the thing below.\nfn f() {\n    x();\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        assert_eq!(o.sections[0].comment.as_deref(), Some("Module docs for the thing below."));
        let src = "fn f() {\n    //! Inner docs.\n    x();\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        assert_eq!(o.sections[0].comment.as_deref(), Some("Inner docs."));
        // JSDoc blocks attach (first sentence only).
        let o = outline_fixture("javascript", "sample.js");
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let parser = flat.iter().find(|s| s.kind == "class").expect("class");
        assert_eq!(parser.comment.as_deref(), Some("A tiny parser state holder."));
        let next = flat.iter().find(|s| s.description == "nextToken() {").expect("next");
        assert_eq!(next.comment.as_deref(), Some("Return the next token, or null at end of input."));
        // Java annotations stay in the range; Javadoc attaches.
        let o = outline_fixture("java", "sample.java");
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let parser = flat.iter().find(|s| s.kind == "class").expect("class");
        assert_eq!(parser.comment.as_deref(), Some("A tiny parser state holder."));
        // License headers never attach (P1 rule, tier 1 too).
        let src = "// Copyright 2026 Someone.\n// Licensed under the MIT license.\n\nfn main() {\n    x();\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        check_ok(&o, src);
        assert_eq!(o.sections[0].kind, "header");
        assert!(o.sections[0].synthetic);
        assert_eq!(o.sections[1].description, "fn main() {");
        assert_eq!(o.sections[1].comment, None);
        let src = "/*\n * Copyright 2026 Someone.\n * Licensed under the MIT license.\n */\n\nint main() {\n    return 0;\n}\n";
        let o = outline_treesitter(src, &opts("c"));
        check_ok(&o, src);
        assert_eq!(o.sections[0].kind, "header");
        assert_eq!(o.sections[1].description, "int main() {");
        assert_eq!(o.sections[1].comment, None);
    }

    #[test]
    fn comment_origin_recorded_per_source() {
        use crate::model::CommentOrigin;
        // Docstring (Python class + method): Body origin, and the
        // docstring line span is recorded for body rendering.
        let o = outline_fixture("python", "sample.py");
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let parser = flat.iter().find(|s| s.description == "class Parser:").expect("class");
        assert_eq!(parser.comment_origin, CommentOrigin::Body);
        assert_eq!(parser.comment_lines, Some((17, 17)), "class docstring line");
        assert_eq!(parser.header_comment(), None, "docstring is never a header suffix");
        let next = flat.iter().find(|s| s.description == "def next_token(self):").expect("next");
        assert_eq!(next.comment_origin, CommentOrigin::Body);
        assert_eq!(next.comment_lines, Some((25, 25)), "method docstring line");
        // Leading doc comment (Rust `///` above the item): Leading
        // origin, no body span, suffix intact.
        let src = "/// Does the thing.\nfn work() {\n    x();\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        let work = &o.sections[0];
        assert_eq!(work.comment.as_deref(), Some("Does the thing."));
        assert_eq!(work.comment_origin, CommentOrigin::Leading);
        assert_eq!(work.comment_lines, None);
        assert_eq!(work.header_comment(), Some("Does the thing."));
        // Inner docs inside the body: Body origin with the
        // inner-doc lines as the span.
        let src = "fn f() {\n    //! Inner docs.\n    x();\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        let f = &o.sections[0];
        assert_eq!(f.comment.as_deref(), Some("Inner docs."));
        assert_eq!(f.comment_origin, CommentOrigin::Body);
        assert_eq!(f.comment_lines, Some((2, 2)));
        assert_eq!(f.header_comment(), None);
        // File-leading `//!` attaches via the preceding-block step
        // (it sits above the first item), so it stays Leading.
        let src = "//! Module docs for the thing below.\nfn f() {\n    x();\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        assert_eq!(o.sections[0].comment_origin, CommentOrigin::Leading);
    }

    #[test]
    fn rust_doc_comment_with_derive_attribute_attaches() {
        // P6 regression test for the E1 hand-check error #33
        // (ripgrep testutil.rs, struct RegexMatcher): a doc comment
        // followed by `#[derive(...)]` was orphaned as a `code` gap
        // leaf because the attribute line sat between the comment
        // block and the struct. The section must start at the doc
        // comment and carry its first sentence.
        let src = "/// A simple regex matcher.\n///\n/// More detail here.\n#[derive(Clone, Debug)]\npub struct RegexMatcher {\n    x: i32,\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn it_works() {\n        assert!(true);\n    }\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let strukt = flat.iter().find(|s| s.kind == "struct").expect("struct");
        assert_eq!(strukt.start_line, 1, "struct must start at its doc comment");
        assert_eq!(strukt.comment.as_deref(), Some("A simple regex matcher."));
        // No orphaned gap leaf for the doc comment / attribute lines.
        assert!(
            !flat.iter().any(|s| s.kind == "code" && s.start_line == 1),
            "doc comment + derive must not be a gap leaf"
        );
        // An attribute with no comment still joins its item's range.
        let module = flat.iter().find(|s| s.kind == "mod").expect("mod tests");
        assert_eq!(module.start_line, 9, "mod must start at its #[cfg(test)] line");
        let test_fn = flat.iter().find(|s| s.description == "fn it_works() {").expect("test fn");
        assert_eq!(test_fn.start_line, 11, "fn must start at its #[test] line");
    }

    #[test]
    fn standalone_comments_make_doc_comment_its_own_section() {
        // Same fixture shape as the derive regression test, with
        // standalone comments on: the doc comment becomes its own
        // `comment` section and the struct carries no annotation —
        // a comment is either a section or an annotation, never
        // both. The `#[derive]` line still joins the struct's
        // range (the attribute walk is not attachment).
        let src = "/// A simple regex matcher.\n///\n/// More detail here.\n#[derive(Clone, Debug)]\npub struct RegexMatcher {\n    x: i32,\n}\n";
        let o = outline_treesitter(
            src,
            &Tier1Options { standalone_comments: true, ..opts("rust") },
        );
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let comment = flat.iter().find(|s| s.kind == "comment").expect("comment section");
        assert_eq!(comment.start_line, 1);
        assert_eq!(comment.end_line, 3);
        let strukt = flat.iter().find(|s| s.kind == "struct").expect("struct");
        assert_eq!(strukt.comment, None, "no annotation in standalone mode");
        assert_eq!(strukt.start_line, 4, "struct still starts at its #[derive] line");
        // And a comment contiguous with uncovered code above it is
        // split out of the gap run instead of swallowed into it.
        let src = "print(1)\n# Comment about foo.\ndef foo():\n    pass\n";
        let o = outline_treesitter(
            src,
            &Tier1Options { standalone_comments: true, ..opts("python") },
        );
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert_eq!(flat[0].kind, "code");
        assert_eq!(flat[0].end_line, 1);
        assert_eq!(flat[1].kind, "comment");
        assert_eq!(flat[1].start_line, 2);
        assert_eq!(flat[1].end_line, 2);
        assert_eq!(flat[2].kind, "fn");
    }

    #[test]
    fn show_comments_drops_annotations_and_comment_sections() {
        // Same fixture shape as the standalone test, with
        // comments dropped: the doc comment leaves no trace at all —
        // no `comment` section, no annotation on the struct — while
        // the `#[derive]` line still joins the struct's range and
        // the doc comment lines are covered as the struct's header
        // lines (partition rule).
        let src = "/// A simple regex matcher.\n///\n/// More detail here.\n#[derive(Clone, Debug)]\npub struct RegexMatcher {\n    x: i32,\n}\n";
        let o = outline_treesitter(
            src,
            &Tier1Options { show_comments: false, ..opts("rust") },
        );
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert!(flat.iter().all(|s| s.kind != "comment"), "no comment sections");
        assert!(flat.iter().all(|s| s.comment.is_none()), "no annotations");
        let strukt = flat.iter().find(|s| s.kind == "struct").expect("struct");
        assert_eq!(strukt.start_line, 1, "struct covers its doc comment as header lines");
        // A comment directly above a fn is covered as the fn's
        // header line, not split out as its own section.
        let src = "print(1)\n# Comment about foo.\ndef foo():\n    pass\n";
        let o = outline_treesitter(
            src,
            &Tier1Options { show_comments: false, ..opts("python") },
        );
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert!(flat.iter().all(|s| s.kind != "comment"), "no comment sections");
        assert!(flat.iter().all(|s| s.comment.is_none()), "no annotations");
        assert_eq!(flat[0].kind, "code");
        assert_eq!(flat[0].end_line, 1);
        let f = flat.iter().find(|s| s.kind == "fn").expect("fn");
        assert_eq!(f.start_line, 2, "fn covers its comment as a header line");
        // A separator comment separated by blank lines from the
        // following fn is folded into that fn as a header line.
        let src = "fn a() {\n    x();\n}\n\n// ----- separator -----\n\nfn b() {\n    y();\n}\n";
        let o = outline_treesitter(
            src,
            &Tier1Options { show_comments: false, ..opts("rust") },
        );
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert!(flat.iter().all(|s| s.kind != "comment"), "no comment sections");
        assert!(flat.iter().all(|s| s.comment.is_none()), "no annotations");
        let b = flat.iter().find(|s| s.description == "fn b() {").expect("fn b");
        assert_eq!(b.start_line, 5, "fn b covers the separator as a header line");
    }

    // -----------------------------------------------------------------
    // Round B: gap/fill overhaul — fold fixes (ASSUMPTIONS item 107).
    // -----------------------------------------------------------------

    #[test]
    fn blank_gap_does_not_extend_section_start() {
        // P1-6 / R16: a section separated from the previous one by
        // blank lines only must start on its own declaration line,
        // not on the preceding blank line (the old fold used the
        // blank line itself as the start when the gap held no
        // non-blank line).
        let src = "fn a() {\n    x();\n}\n\n\nfn b() {\n    y();\n}\n";
        let o = outline_treesitter(src, &Tier1Options { show_comments: false, ..opts("rust") });
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let b = flat.iter().find(|s| s.description == "fn b() {").expect("fn b");
        assert_eq!(b.start_line, 6, "fn b must start on its own line, not the blank line above");
        let a = flat.iter().find(|s| s.description == "fn a() {").expect("fn a");
        assert_eq!((a.start_line, a.end_line), (1, 3));
    }

    #[test]
    fn trailing_comments_do_not_extend_section_end() {
        // P1-3: trailing commented-out code separated from the last
        // section by a blank line must not be folded into that
        // section — it is its own `comment` leaf instead.
        let src = "fn a() {\n    x();\n}\n\n// commented-out test code\n// var numbers = [1, 2, 3]\n// debugPrint(numbers)\n";
        let o = outline_treesitter(src, &Tier1Options { show_comments: false, ..opts("rust") });
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let a = flat.iter().find(|s| s.description == "fn a() {").expect("fn a");
        assert_eq!((a.start_line, a.end_line), (1, 3), "trailing comments must not extend the fn");
        let comment = flat.iter().find(|s| s.kind == "comment").expect("trailing comment leaf");
        assert_eq!((comment.start_line, comment.end_line), (5, 7));
    }

    #[test]
    fn contiguous_trailing_comment_still_folds_into_section() {
        // The mirror of the P1-3 case: with no blank line between
        // the section end and the trailing comment, the comment is
        // contiguous and still folds in as trailer lines.
        let src = "fn a() {\n    x();\n}\n// trailing note\n";
        let o = outline_treesitter(src, &Tier1Options { show_comments: false, ..opts("rust") });
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let a = flat.iter().find(|s| s.description == "fn a() {").expect("fn a");
        assert_eq!((a.start_line, a.end_line), (1, 4));
        assert!(flat.iter().all(|s| s.kind != "comment"), "no comment section when contiguous");
    }

    #[test]
    fn shebang_counts_as_code_not_comment() {
        // A shebang line is code, not a comment: it must not be
        // folded into the following section as a header line.
        let src = "#!/usr/bin/env python3\n\ndef f():\n    pass\n";
        let o = outline_treesitter(src, &Tier1Options { show_comments: false, ..opts("python") });
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let f = flat.iter().find(|s| s.kind == "fn").expect("fn");
        assert_eq!(f.start_line, 3, "fn must not absorb the shebang as a header line");
        let leaf = flat
            .iter()
            .find(|s| s.start_line == 1 && s.end_line == 1)
            .expect("shebang leaf");
        assert_eq!(leaf.start_line, 1);
    }

    #[test]
    fn comment_gap_adjacent_to_previous_folds_into_previous() {
        // P4-6: a comment adjacent to the previous section's end
        // and separated by a blank from the next folds into the
        // previous as trailer lines, not into the next as a header
        // line (the Haskell `main` case: the trailing comment of
        // `quicksort`'s last clause was attributed to `main`).
        let src = "fn a() {\n    x();\n}\n// trailing note\n\nfn b() {\n    y();\n}\n";
        let o = outline_treesitter(src, &Tier1Options { show_comments: false, ..opts("rust") });
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let a = flat.iter().find(|s| s.description == "fn a() {").expect("fn a");
        assert_eq!((a.start_line, a.end_line), (1, 4), "trailing comment folds into fn a");
        let b = flat.iter().find(|s| s.description == "fn b() {").expect("fn b");
        assert_eq!(b.start_line, 6, "fn b must not absorb the comment above the blank");
    }

    #[test]
    fn comment_gap_adjacent_to_next_folds_into_next() {
        // The mirror case: separated from the previous by a blank,
        // adjacent to the next — the comment folds into the next
        // section (unchanged behaviour).
        let src = "fn a() {\n    x();\n}\n\n// doc for b\nfn b() {\n    y();\n}\n";
        let o = outline_treesitter(src, &Tier1Options { show_comments: false, ..opts("rust") });
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let a = flat.iter().find(|s| s.description == "fn a() {").expect("fn a");
        assert_eq!((a.start_line, a.end_line), (1, 3));
        let b = flat.iter().find(|s| s.description == "fn b() {").expect("fn b");
        assert_eq!(b.start_line, 5, "doc comment folds into fn b");
    }

    // -----------------------------------------------------------------
    // Round B: gap/fill overhaul — docstring spans + delimiter
    // folds (ASSUMPTIONS items 108-109).
    // -----------------------------------------------------------------

    #[test]
    fn module_docstring_is_one_leaf() {
        // P4-1: a module docstring is one leaf, not one section per
        // paragraph (runs inside one triple-quoted string span
        // merge, across blank lines).
        let src = "\"\"\"\nPara one.\n\nPara two.\n\nPara three.\n\"\"\"\n\ndef f():\n    pass\n";
        for show in [true, false] {
            let o = outline_treesitter(src, &Tier1Options { show_comments: show, ..opts("python") });
            check_ok(&o, src);
            let mut flat = Vec::new();
            flatten(&o.sections, &mut flat);
            assert_eq!(flat.len(), 2, "one docstring leaf + fn (show={show}): {flat:?}");
            let doc = &flat[0];
            assert_eq!((doc.start_line, doc.end_line), (1, 7), "docstring is one leaf (show={show})");
            assert_eq!(doc.kind, "comment");
            assert_eq!(flat[1].description, "def f():");
        }
    }

    #[test]
    fn bare_closers_fold_into_neighbours() {
        // P4-3: a blank-separated bare closer (`});`) is not a
        // section of its own — it folds into the neighbouring
        // section as a trailer line.
        let src = "fn a() {\n    x();\n}\n\n});\n\nfn b() {\n    y();\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert!(
            flat.iter().all(|s| s.description != "});"),
            "no bare-closer section: {flat:?}"
        );
        let a = flat.iter().find(|s| s.description == "fn a() {").expect("fn a");
        assert_eq!((a.start_line, a.end_line), (1, 5), "closer folds into fn a as a trailer line");
        let b = flat.iter().find(|s| s.description == "fn b() {").expect("fn b");
        assert_eq!(b.start_line, 7);
    }

    // -----------------------------------------------------------------
    // Round B: split hygiene (ASSUMPTIONS item 110).
    // -----------------------------------------------------------------

    #[test]
    fn split_parts_never_start_inside_leading_doc_comment() {
        // P1-4/5, P4-2/7: a fn with a long doc comment that splits
        // must not produce a part titled with a comment line, or a
        // part starting inside the doc comment; part 2's description
        // is a body line, not the declaration repeated.
        let mut src = String::new();
        for i in 0..40 {
            src.push_str(&format!("/// doc line {i}\n"));
        }
        src.push_str("fn big() {\n");
        for i in 0..120 {
            src.push_str(&format!("    let x{i} = {i};\n"));
        }
        src.push_str("}\n");
        let o = outline_treesitter(
            &src,
            &Tier1Options { max_section_lines: 50, ..opts("rust") },
        );
        check_ok(&o, &src);
        assert!(o.splits > 0, "162-line fn must split at max 50");
        let parts = &o.sections[0].children;
        assert_eq!(parts.len(), 4, "parts: {parts:?}");
        // No part is titled with a comment line.
        for p in parts {
            assert!(
                !p.description.starts_with("///")
                    && !p.description.starts_with("/**")
                    && !p.description.starts_with('*'),
                "part titled with a comment line: {:?}",
                p.description
            );
        }
        // Part 1 covers the whole doc comment; its description is
        // the first code line (the declaration).
        assert_eq!((parts[0].start_line, parts[0].end_line), (1, 41));
        assert_eq!(parts[0].description, "fn big() {");
        // Part 2 starts after the doc comment, on a body line.
        assert_eq!(parts[1].start_line, 42);
        assert_eq!(parts[1].description, "let x0 = 0;");
        // Parts tile the fn exactly, within the size cap.
        assert_eq!(parts[3].end_line, 162);
        assert!(parts.iter().all(|p| p.line_count() <= 50));
    }

    // -----------------------------------------------------------------
    // Round B: shared closing line (ASSUMPTIONS item 111).
    // -----------------------------------------------------------------

    #[test]
    fn shared_closing_line_belongs_to_next_sibling() {
        // The pre-existing tier1 property seed (ASSUMPTIONS item
        // 89): when `}` and `impl` share one line, the struct and
        // the impl overlap on that line. The shared line belongs to
        // the later sibling: struct L1-2, impl L3-7, `fn new` still
        // nested under the impl.
        let src = "struct S {\n    f: i32,\n}impl S {\n    fn new() -> Self {\n        Self { f: 0 }\n    }\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let strukt = flat.iter().find(|s| s.kind == "struct").expect("struct");
        assert_eq!((strukt.start_line, strukt.end_line), (1, 2));
        let imp = flat.iter().find(|s| s.kind == "impl").expect("impl");
        assert_eq!((imp.start_line, imp.end_line), (3, 7));
        let f = flat.iter().find(|s| s.description == "fn new() -> Self {").expect("fn new");
        assert_eq!((f.start_line, f.end_line), (4, 6));
        assert!(
            imp.children.iter().any(|c| c.description == "fn new() -> Self {"),
            "fn new must stay nested under the impl"
        );
        // And the proptest seed's own spelling (a newline between
        // `}impl` and ` S {`) also verifies.
        let src = "struct S {\n    f: i32,\n}impl\n S {\n    fn new() -> Self {\n        Self { f: 0 }\n    }\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let strukt = flat.iter().find(|s| s.kind == "struct").expect("struct");
        assert_eq!((strukt.start_line, strukt.end_line), (1, 2));
        let imp = flat.iter().find(|s| s.kind == "impl").expect("impl");
        assert_eq!((imp.start_line, imp.end_line), (3, 8));
    }

    // -----------------------------------------------------------------
    // Health check + timeout.
    // -----------------------------------------------------------------

    #[test]
    fn health_check_partial_errors_stay_tier1() {
        let src = "struct Good {\n    x: i32,\n}\n\nfn broken( {\n    x();\n}\n\nfn fine() {\n    y();\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        assert!(!o.fallback, "small error share must stay tier 1");
        assert_eq!(o.tier, Tier::Treesitter);
        assert!(o.error_region_lines > 0, "broken fn must count error lines");
        assert!(o.error_region_lines < 4, "only the broken lines are errors, got {}", o.error_region_lines);
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert!(flat.iter().any(|s| s.description == "fn fine() {"), "good fn survives");
    }

    #[test]
    fn health_check_mostly_broken_falls_back_wholly() {
        // Forty unclosed braces: the parser's error nodes cover
        // every line (share 1.00). Stray closing braces, by
        // contrast, recover at 0.05 — tree-sitter skips them.
        let src = "{\n".repeat(40);
        let o = outline_treesitter(&src, &opts("rust"));
        assert!(o.fallback, "mostly-broken file must fall back");
        assert_eq!(o.tier, Tier::Generic);
        assert_eq!(o.fallback_reason, Some("error-share"));
        assert!(!o.sections.is_empty(), "fallback never prints nothing");
        check_ok(&o, &src);
    }

    #[test]
    fn parse_timeout_falls_back_instead_of_hanging() {
        // 200 KB of unbalanced parens: far too slow for a 1 us
        // deadline, so the progress callback must halt the parse.
        let src = "(".repeat(200_000);
        let mut o = opts("rust");
        o.parse_timeout_micros = 1;
        let outcome = outline_treesitter(&src, &o);
        assert!(outcome.fallback, "timed-out parse must fall back");
        assert_eq!(outcome.tier, Tier::Generic);
        assert_eq!(outcome.fallback_reason, Some("parse-timeout-or-no-grammar"));
        assert!(!outcome.sections.is_empty());
    }

    #[test]
    fn unknown_language_falls_back_to_generic() {
        let src = "def f():\n    pass\n";
        let mut o = opts("klingon");
        o.lang = "klingon".to_string();
        let outcome = outline_treesitter(src, &o);
        assert!(outcome.fallback);
        assert_eq!(outcome.tier, Tier::Generic);
        assert!(!outcome.sections.is_empty());
    }

    // -----------------------------------------------------------------
    // Deep nesting, partition, id stability.
    // -----------------------------------------------------------------

    #[test]
    fn ten_thousand_level_nesting_does_not_overflow() {
        // 10,000 nested Rust mods (one line each: cheap to generate
        // and parse, unlike 10,000 Python defs, whose growing
        // indentation is ~200 MB of source and parses too slowly
        // for the default timeout): parser, iterative walk, arena
        // build and verification must all cope.
        let mut src = String::new();
        for i in 0..10_000 {
            src.push_str(&format!("mod m{i} {{\n"));
        }
        src.push_str("fn f() {\n    x();\n}\n");
        for _ in 0..10_000 {
            src.push_str("}\n");
        }
        let o = outline_treesitter(&src, &opts("rust"));
        assert!(!o.fallback, "nested mods must stay tier 1: {:?}", o.fallback_reason);
        assert_eq!(count_all(&o.sections), 10_001);
        assert_eq!(o.sections.len(), 1);
        // The deepest section is the innermost `fn f()`.
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert_eq!(flat.last().unwrap().description, "fn f() {");
        check_ok(&o, &src);
        // And 500 nested Python defs, for the indent-language path.
        let mut src = String::new();
        for i in 0..500 {
            src.push_str(&"    ".repeat(i));
            src.push_str(&format!("def f{i}():\n"));
        }
        src.push_str(&"    ".repeat(500));
        src.push_str("pass\n");
        let o = outline_treesitter(&src, &opts("python"));
        assert!(!o.fallback, "nested defs must stay tier 1: {:?}", o.fallback_reason);
        assert_eq!(count_all(&o.sections), 500);
        check_ok(&o, &src);
    }

    #[test]
    fn ten_thousand_level_nesting_drops_on_a_small_stack() {
        // Regression test for the Windows stack overflow (tier-1
        // 10,000-level test): same shared cause as the tier-3 test
        // — the 10,000-deep tree dropped through the derived
        // recursive `Drop`. The whole tier-1 pipeline plus the drop
        // runs on a 1 MiB thread.
        let child = std::thread::Builder::new()
            .stack_size(1 << 20)
            .spawn(|| {
                let mut src = String::new();
                for i in 0..10_000 {
                    src.push_str(&format!("mod m{i} {{\n"));
                }
                src.push_str("fn f() {\n    x();\n}\n");
                for _ in 0..10_000 {
                    src.push_str("}\n");
                }
                let o = outline_treesitter(&src, &opts("rust"));
                assert!(!o.fallback, "nested mods must stay tier 1: {:?}", o.fallback_reason);
                assert_eq!(count_all(&o.sections), 10_001);
                let mut flat = Vec::new();
                flatten(&o.sections, &mut flat);
                assert_eq!(flat.last().unwrap().description, "fn f() {");
                check_ok(&o, &src);
                drop(flat);
                drop(o);
            })
            .unwrap();
        assert!(
            child.join().is_ok(),
            "10,000-deep tier-1 tree must drop on a 1 MiB stack"
        );
    }

    #[test]
    fn tier1_partition_and_split_merge_on_real_code() {
        // Oversized tier-1 leaf splits; tiny runs merge (rules.rs
        // reused, not duplicated).
        let mut src = String::from("fn big() {\n");
        for i in 0..320 {
            src.push_str(&format!("    let x{i} = {i};\n"));
        }
        src.push_str("}\n");
        let o = outline_treesitter(&src, &opts("rust"));
        check_ok(&o, &src);
        assert!(o.splits > 0, "320-line fn must split");
        assert_eq!(o.sections[0].children.len(), 3);
        assert!(o.sections[0].children.iter().all(|p| p.kind.starts_with("part ")));
        // Ranges include the closing delimiter line.
        assert_eq!((o.sections[0].start_line, o.sections[0].end_line), (1, 322));
    }

    #[test]
    fn member_declarations_are_sections() {
        // Struct fields, interface methods, enum variants and trait
        // methods are member declarations: named, no body by nature.
        // They are sections via the override table's
        // `allow_single_line` rules (spec item 101), even though
        // they are single-line. A single-line *function* is still
        // not a section (spec item 33): the carve-out is for
        // members, not functions.
        let go = "package p\n\ntype S interface {\n\tArea() float64\n}\n\ntype P struct {\n\tX int\n\tY int\n}\n\nfunc f() {}\n";
        let o = outline_treesitter(go, &opts("go"));
        check_ok(&o, go);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let descs: Vec<&str> = flat.iter().map(|s| s.description.as_str()).collect();
        assert!(descs.contains(&"Area() float64"), "interface method: {descs:?}");
        assert!(descs.contains(&"X int"), "struct field: {descs:?}");
        assert!(descs.contains(&"Y int"), "struct field: {descs:?}");
        // The single-line fn is still present as a line, but only as
        // a `code` gap leaf — never as an `fn` section.
        let f = flat.iter().find(|s| s.description == "func f() {}").expect("single-line fn line");
        assert_eq!(f.kind, "code", "single-line fn must be a code leaf, not an fn section");

        let rs = "struct P {\n    x: i32,\n}\n\nenum S {\n    A,\n    B(u8),\n}\n\ntrait D {\n    fn draw(&self);\n}\n";
        let o = outline_treesitter(rs, &opts("rust"));
        check_ok(&o, rs);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let descs: Vec<&str> = flat.iter().map(|s| s.description.as_str()).collect();
        assert!(descs.contains(&"x: i32,"), "struct field: {descs:?}");
        assert!(descs.contains(&"A,"), "enum variant: {descs:?}");
        assert!(descs.contains(&"B(u8),"), "enum variant: {descs:?}");
        assert!(descs.contains(&"fn draw(&self);"), "trait method: {descs:?}");
    }

    #[test]
    fn trailing_comment_does_not_extend_first_member() {
        // A trailing comment on the parent's declaration line
        // belongs to that line's code, not to the first member
        // below: the member's range must start at its own line,
        // not at the parent's doc comment (spec item 101).
        let go = "package p\n\n// P is a point.\ntype P struct { // tag\n\tX int\n\tY int\n}\n";
        let o = outline_treesitter(go, &opts("go"));
        check_ok(&o, go);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let field = flat.iter().find(|s| s.description == "X int").expect("field X");
        assert_eq!((field.start_line, field.end_line), (5, 5));
        let strukt = flat.iter().find(|s| s.description.starts_with("type P struct")).expect("struct");
        assert_eq!((strukt.start_line, strukt.end_line), (3, 7));
    }

    #[test]
    fn gap_leaves_are_marked_gap_and_synthetic() {
        // Every leaf produced by `gap_leaf` is a gap: `gap=true`
        // and `synthetic=true`, not just license headers. Real
        // sections stay `gap=false` (Round A model fix).
        // (Top-level assignments used to be the `code` leaf here;
        // since Round C they are `assignment` sections, so the
        // leaf is bare statements instead.)
        let src = "print(1)\nprint(2)\n\ndef greet():\n    return 1\n\n# standalone note\n\ndef bye():\n    return 0\n";
        let o = outline_treesitter(src, &opts("python"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        // Top-level bare statements: one `code` gap leaf.
        let code = flat.iter().find(|s| s.kind == "code" && s.start_line == 1).expect("code gap leaf");
        assert_eq!((code.start_line, code.end_line), (1, 2));
        assert!(code.gap, "code gap leaf must have gap=true");
        assert!(code.synthetic, "code gap leaf must have synthetic=true");
        // Standalone comment run between the functions: a `comment`
        // gap leaf (separated by blanks, so it attaches to neither).
        let comment = flat.iter().find(|s| s.kind == "comment").expect("comment gap leaf");
        assert_eq!((comment.start_line, comment.end_line), (7, 7));
        assert!(comment.gap, "comment gap leaf must have gap=true");
        assert!(comment.synthetic, "comment gap leaf must have synthetic=true");
        // Real declarations are not gaps.
        let f = flat.iter().find(|s| s.kind == "fn" && s.description.starts_with("def greet")).expect("fn greet");
        assert!(!f.gap, "real fn must have gap=false");
        assert!(!f.synthetic, "real fn must have synthetic=false");
    }

    #[test]
    fn python_module_and_class_assignments_are_sections() {
        // P2-1: module-level assignments and class attributes are
        // sections (override-table `assignment` rule, name via the
        // `left` field); assignments inside a function or lambda
        // never are (parent-context condition), and neither are
        // assignments whose leftmost identifier is not a plain
        // name (subscript / attribute / tuple pattern).
        let py = "VERSION = \"1.0\"\nMAX_ITEMS = 100\n\n\nclass Parser:\n    x = 1\n    y: int = 2\n    z: str\n\n    def __init__(self, src):\n        self.src = src\n        local = 1\n\n\ndef f():\n    a = 1\n    return a\n\n\narr = [1]\narr[0] = 9\nobj.attr = 2\na, b = 1, 2\n";
        let o = outline_treesitter(py, &opts("python"));
        check_ok(&o, py);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let descs: Vec<&str> = flat.iter().map(|s| s.description.as_str()).collect();
        for want in ["VERSION = \"1.0\"", "MAX_ITEMS = 100", "x = 1", "y: int = 2", "z: str", "arr = [1]"] {
            assert!(descs.contains(&want), "assignment section {want}: {descs:?}");
            let s = flat.iter().find(|s| s.description == want).unwrap();
            assert_eq!(s.kind, "assignment", "{want} kind");
            assert!(!s.gap && !s.synthetic, "{want} is a real section");
        }
        // Negative cases: nothing inside a function body, and no
        // subscript / attribute / tuple assignment, is a section.
        for not in ["self.src = src", "local = 1", "a = 1", "arr[0] = 9", "obj.attr = 2", "a, b = 1, 2"] {
            assert!(
                !flat.iter().any(|s| s.description == *not && s.kind == "assignment"),
                "must not be an assignment section: {not}: {descs:?}"
            );
        }
        // The class attributes nest under the class, the module
        // constants are top-level.
        let cls = flat.iter().find(|s| s.description == "class Parser:").expect("class");
        let attr = flat.iter().find(|s| s.description == "x = 1").unwrap();
        assert!(attr.start_line > cls.start_line && attr.end_line <= cls.end_line);
    }

    #[test]
    fn c_file_scope_declarations_are_sections() {
        // P2: C file-scope declarations are sections (name via the
        // `declarator` field); prototypes are included (decision 8);
        // locals inside a function body never are; enumerators are
        // sections; a stray error-recovery `declaration` for a
        // qualifier-only line (`noinline`, `static
        // noinline_for_stack`) never is — it has no `;`.
        let c = "int gvar;\nstatic const int MAX = 10;\nint proto(int x);\nint arr[4];\nint *ptr;\n\nenum Color {\n    RED,\n    GREEN = 2,\n    BLUE\n};\n\nint main(void) {\n    int local = 1;\n    return local;\n}\n";
        let o = outline_treesitter(c, &opts("c"));
        check_ok(&o, c);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let descs: Vec<&str> = flat.iter().map(|s| s.description.as_str()).collect();
        for want in ["int gvar;", "static const int MAX = 10;", "int proto(int x);", "int arr[4];", "int *ptr;"] {
            assert!(descs.contains(&want), "declaration section {want}: {descs:?}");
            let s = flat.iter().find(|s| s.description == want).unwrap();
            assert_eq!(s.kind, "decl", "{want} kind");
        }
        for want in ["RED,", "GREEN = 2,", "BLUE"] {
            assert!(descs.contains(&want), "enumerator section {want}: {descs:?}");
            let s = flat.iter().find(|s| s.description == want).unwrap();
            assert_eq!(s.kind, "enumerator", "{want} kind");
        }
        assert!(
            !flat.iter().any(|s| s.description.contains("int local")),
            "local declaration must not be a section: {descs:?}"
        );

        // Qualifier-only lines do not become declaration sections:
        // the stray node tree-sitter builds for them lacks `;`.
        let c2 = "noinline\nstatic unsigned long long simple_strntoull(const char *startp)\n{\n\treturn 0;\n}\n\n/* doc */\nstatic noinline_for_stack\nstruct fmt format_decode(struct fmt fmt)\n{\n\treturn fmt;\n}\n";
        let o = outline_treesitter(c2, &opts("c"));
        check_ok(&o, c2);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let descs: Vec<&str> = flat.iter().map(|s| s.description.as_str()).collect();
        assert!(
            !flat.iter().any(|s| s.kind == "decl"),
            "no declaration section from qualifier lines: {descs:?}"
        );
        assert!(
            flat.iter().any(|s| s.kind == "fn" && s.description.contains("format_decode")),
            "format_decode is still an fn section: {descs:?}"
        );

        // A struct definition with a trailing variable
        // (`struct S { ... } s;`) is the struct's section, not a
        // variable section titled `} s;`.
        let c3 = "struct S {\n    int x;\n} s;\n";
        let o = outline_treesitter(c3, &opts("c"));
        check_ok(&o, c3);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert!(
            !flat.iter().any(|s| s.description == "} s;"),
            "struct-with-variable must not gain a `}} s;` section: {flat:?}"
        );
        assert!(flat.iter().any(|s| s.kind == "struct" && s.description == "struct S {"));
    }

    #[test]
    fn bodiless_methods_enum_members_and_property_rules() {
        // Bodiless/interface methods are sections (no body by
        // nature); a single-line method WITH a block body stays a
        // `code` leaf (item 33 lock); Java enum constants and C#
        // properties are sections.
        let java = "interface I {\n    void m();\n    int n(String s);\n}\n\nclass C {\n    void f() {}\n\n    void g() {\n        int x = 1;\n    }\n\n    enum E {\n        A,\n        B\n    }\n}\n";
        let o = outline_treesitter(java, &opts("java"));
        check_ok(&o, java);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let descs: Vec<&str> = flat.iter().map(|s| s.description.as_str()).collect();
        for want in ["void m();", "int n(String s);"] {
            assert!(descs.contains(&want), "bodiless method {want}: {descs:?}");
            assert_eq!(flat.iter().find(|s| s.description == want).unwrap().kind, "method");
        }
        let f = flat.iter().find(|s| s.description == "void f() {}");
        assert!(
            f.is_none() || f.unwrap().kind != "method",
            "single-line block method must not be a method section: {descs:?}"
        );
        assert!(flat.iter().any(|s| s.kind == "method" && s.description.contains("void g()")));
        for want in ["A,", "B"] {
            assert!(descs.contains(&want), "enum constant {want}: {descs:?}");
            assert_eq!(flat.iter().find(|s| s.description == want).unwrap().kind, "enum_constant");
        }

        let cs = "class C {\n    public int Prop { get; set; }\n\n    void M();\n\n    int N() => 42;\n\n    void O() {}\n\n    void P() {\n        int x = 1;\n    }\n}\n";
        let o = outline_treesitter(cs, &opts("csharp"));
        check_ok(&o, cs);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let descs: Vec<&str> = flat.iter().map(|s| s.description.as_str()).collect();
        let prop = flat.iter().find(|s| s.description.contains("Prop { get; set; }")).expect("property");
        assert_eq!(prop.kind, "property", "C# property: {descs:?}");
        for want in ["void M();", "int N() => 42;"] {
            assert!(descs.contains(&want), "bodiless/arrow method {want}: {descs:?}");
            assert_eq!(flat.iter().find(|s| s.description == want).unwrap().kind, "method");
        }
        let oo = flat.iter().find(|s| s.description == "void O() {}");
        assert!(
            oo.is_none() || oo.unwrap().kind != "method",
            "single-line block method must not be a method section: {descs:?}"
        );
        assert!(flat.iter().any(|s| s.kind == "method" && s.description.contains("void P()")));
    }

    #[test]
    fn qualifier_lines_join_the_function_below() {
        // P4-5: a qualifier-only / declaration-continuation line
        // immediately above a function (`noinline`,
        // `static noinline_for_stack`) belongs to the function,
        // not to a gap leaf of its own — and it must not block the
        // doc comment above it from attaching to the function.
        let c = "noinline\nstatic unsigned long long simple_strntoull(const char *startp)\n{\n\treturn 0;\n}\n\n/*\n * Helper function to decode printf style format.\n */\nstatic noinline_for_stack\nstruct fmt format_decode(struct fmt fmt)\n{\n\treturn fmt;\n}\n";
        let o = outline_treesitter(c, &opts("c"));
        check_ok(&o, c);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let descs: Vec<&str> = flat.iter().map(|s| s.description.as_str()).collect();
        assert!(
            !flat.iter().any(|s| s.description == "noinline"),
            "no section titled `noinline`: {descs:?}"
        );
        assert!(
            !flat.iter().any(|s| s.description == "static noinline_for_stack"),
            "no section titled `static noinline_for_stack`: {descs:?}"
        );
        let f1 = flat
            .iter()
            .find(|s| s.kind == "fn" && s.description.contains("simple_strntoull"))
            .expect("simple_strntoull fn");
        assert_eq!((f1.start_line, f1.end_line), (1, 5));
        let f2 = flat
            .iter()
            .find(|s| s.kind == "fn" && s.description.contains("format_decode"))
            .expect("format_decode fn");
        assert_eq!((f2.start_line, f2.end_line), (7, 14));
        assert!(
            f2.comment.as_deref().map(|c| c.contains("Helper function")).unwrap_or(false),
            "doc comment attaches above the qualifier line: {:?}",
            f2.comment
        );
    }

    #[test]
    fn haskell_same_binding_clauses_merge_into_one_section() {
        // P4-6: adjacent clauses of one Haskell binding are one
        // section — the signature and the single-line clauses join
        // the multi-line clause, and the binding's trailing comment
        // folds into it, not into the next binding.
        let hs = "module Sorts.QuickSort where\n\nlistToSort :: [Int]\nlistToSort = [13, 2, 3]\n\nquicksort :: (Ord a) => [a] -> [a]\nquicksort [] = [] -- Empty list is empty.\nquicksort [x] = [x] -- Singleton list is always trivially sorted.\nquicksort (x:xs) =\n  quicksort [a | a <- xs, a <= x] ++ [x] ++ quicksort [a | a <- xs, a > x]\n  -- x is the pivot, left quicksort returns smaller sorted and right quicksort bigger sorted\n\nmain = do\n    putStrLn \"hello\"\n";
        // Dropped-comments mode, as in the P4-6 report: the trailing
        // comment folds into the binding, not into `main`.
        let o = outline_treesitter(hs, &Tier1Options { show_comments: false, ..opts("haskell") });
        check_ok(&o, hs);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let qs: Vec<&&Section> = flat
            .iter()
            .filter(|s| s.kind == "fn" && s.description.starts_with("quicksort"))
            .collect();
        assert_eq!(qs.len(), 1, "quicksort is one section: {flat:?}");
        assert_eq!((qs[0].start_line, qs[0].end_line), (6, 11));
        // No gap leaf left of the signature + single-line clauses.
        assert!(
            !flat.iter().any(|s| s.kind == "code" && s.start_line == 6),
            "no separate gap leaf for the signature/clauses: {flat:?}"
        );
        let main = flat.iter().find(|s| s.kind == "fn" && s.description.starts_with("main")).expect("main");
        assert_eq!((main.start_line, main.end_line), (13, 14));
        // The other binding is untouched: its signature + bind stay
        // one grouped gap leaf.
        let list = flat.iter().find(|s| s.description.starts_with("listToSort ::")).expect("listToSort");
        assert_eq!((list.start_line, list.end_line), (3, 4));

        // Nested: two multi-line clauses of one local binding in a
        // `where` clause merge into one section under the parent.
        let hs2 = "f x = g x\n  where\n    g 0 =\n      0\n    g n =\n      n + 1\n";
        let o = outline_treesitter(hs2, &opts("haskell"));
        check_ok(&o, hs2);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let gs: Vec<&&Section> = flat
            .iter()
            .filter(|s| s.kind == "fn" && s.description.starts_with("g "))
            .collect();
        assert_eq!(gs.len(), 1, "nested g clauses are one section: {flat:?}");
        assert_eq!((gs[0].start_line, gs[0].end_line), (3, 6));
    }

    #[test]
    fn imports_group_lists_each_member() {
        // Round C: an `imports` group records each import node as
        // a member, so the grouped imports are recoverable beyond
        // the group's first line.
        let py = "import os\nimport sys\nfrom collections import defaultdict\n\ndef f():\n    pass\n";
        let o = outline_treesitter(py, &opts("python"));
        check_ok(&o, py);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let imports = flat.iter().find(|s| s.kind == "imports").expect("imports group");
        assert_eq!((imports.start_line, imports.end_line), (1, 3));
        assert_eq!(imports.members.len(), 3);
        assert_eq!(imports.members[0].line, 1);
        assert_eq!(imports.members[0].text, "import os");
        assert_eq!(imports.members[0].kind, "import");
        assert_eq!(imports.members[1].line, 2);
        assert_eq!(imports.members[1].text, "import sys");
        assert_eq!(imports.members[2].line, 3);
        assert_eq!(imports.members[2].text, "from collections import defaultdict");
    }

    #[test]
    fn gap_leaf_lists_one_member_per_line() {
        // Round C: a gap leaf records one member per
        // declaration-like line in its run, so the grouped lines
        // are recoverable.
        let src = "print(1)\nprint(2)\nprint(3)\n\ndef f():\n    pass\n";
        let o = outline_treesitter(src, &opts("python"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let leaf = flat.iter().find(|s| s.kind == "code" && s.start_line == 1).expect("code gap leaf");
        assert_eq!((leaf.start_line, leaf.end_line), (1, 3));
        assert_eq!(leaf.members.len(), 3);
        assert_eq!(leaf.members[0].line, 1);
        assert_eq!(leaf.members[0].text, "print(1)");
        assert_eq!(leaf.members[0].kind, "code");
        assert_eq!(leaf.members[2].line, 3);
        assert_eq!(leaf.members[2].text, "print(3)");
    }

    #[test]
    fn shared_line_sections_have_complete_byte_spans() {
        // Check 2: `}impl S {` — the two siblings share line 3.
        // The line ranges cannot both be complete without
        // overlapping (the struct's line range ends at L2, the
        // impl's starts at L3), but the byte spans are the
        // authoritative source spans: the struct's span covers its
        // closing `}`, the impl's starts at `impl`, and they do
        // not overlap.
        let src = "struct S {\n f: i32,\n}impl S {\n fn new() -> Self {\n Self { f: 0}\n}\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        check_ok(&o, src);
        assert_eq!(o.sections.len(), 2);
        let st = &o.sections[0];
        let im = &o.sections[1];
        assert_eq!(st.kind, "struct");
        assert_eq!((st.start_line, st.end_line), (1, 2));
        assert_eq!((st.start_byte, st.end_byte), (Some(0), Some(21)));
        assert_eq!(&src[st.start_byte.unwrap()..st.end_byte.unwrap()], "struct S {\n f: i32,\n}");
        assert_eq!(im.kind, "impl");
        assert_eq!((im.start_line, im.end_line), (3, 7));
        assert_eq!((im.start_byte, im.end_byte), (Some(21), Some(67)));
        assert!(src[im.start_byte.unwrap()..].starts_with("impl S {"));
        assert!(st.end_byte.unwrap() <= im.start_byte.unwrap());
    }

    #[test]
    fn anonymous_functions_are_sections() {
        // P1-2: an anonymous function is a section (multi-line,
        // function-like kind with a body), using the node itself
        // as the description node. The Lua case: an outer
        // `return function(` spans the function, with a named
        // `inner` function nested inside it — and no gap leaf is
        // titled `return function(`.
        let lua = "local M = {}\n\nfunction M.make()\n  return function(x)\n    local function inner(y)\n      return y * 2\n    end\n    return inner(x)\n  end\nend\n\nreturn M\n";
        let o = outline_treesitter(lua, &opts("lua"));
        check_ok(&o, lua);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let descs: Vec<&str> = flat.iter().map(|s| s.description.as_str()).collect();
        // ...and no gap leaf is titled `return function(` (the
        // P1-2 phantom: the anonymous function used to tile into a
        // `code` leaf named after its first line).
        assert!(
            !flat.iter().any(|s| s.kind == "code" && s.description.starts_with("return function(")),
            "the anonymous function must be an fn section, not a code gap leaf: {descs:?}"
        );
        let outer = flat
            .iter()
            .find(|s| s.kind == "fn" && s.description.contains("return function(x)"))
            .expect("anonymous outer function is an fn section");
        assert_eq!((outer.start_line, outer.end_line), (4, 9));
        assert!(!outer.gap && !outer.synthetic, "anonymous fn is a real section");
        let inner = flat
            .iter()
            .find(|s| s.kind == "fn" && s.description.contains("local function inner"))
            .expect("named inner function nested inside");
        assert_eq!((inner.start_line, inner.end_line), (5, 7));
        // The named outer function still contains the anonymous one.
        let make = flat
            .iter()
            .find(|s| s.kind == "fn" && s.description.contains("function M.make"))
            .expect("M.make");
        assert!(make.start_line <= outer.start_line && make.end_line >= outer.end_line);

        // No duplicate: an arrow function assigned to a const is
        // already the `variable_declarator` rule's section; the
        // arrow itself must not nest a second fn section inside it.
        let js = "const double = (n) => {\n  return n * 2;\n};\n\nconst f = function (x) {\n  return x + 1;\n};\n";
        let o = outline_treesitter(js, &opts("javascript"));
        check_ok(&o, js);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let fns: Vec<&&Section> = flat.iter().filter(|s| s.kind == "fn").collect();
        assert_eq!(fns.len(), 2, "one fn section per assigned function: {fns:?}");
        assert!(fns.iter().any(|s| s.description.contains("const double")));
        assert!(fns.iter().any(|s| s.description.contains("const f = function")));

        // A callback passed to a call is an anonymous section too.
        let js2 = "items.map((x) => {\n  return x * 2;\n});\n";
        let o = outline_treesitter(js2, &opts("javascript"));
        check_ok(&o, js2);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert!(
            flat.iter().any(|s| s.kind == "fn" && s.start_line == 1),
            "map callback is an fn section: {flat:?}"
        );

        // Single-line policy preserved: a one-line anonymous
        // function is still a `code` leaf, never an fn section.
        let js3 = "const g = (x) => x + 1;\n";
        let o = outline_treesitter(js3, &opts("javascript"));
        check_ok(&o, js3);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert!(
            !flat.iter().any(|s| s.kind == "fn"),
            "single-line arrow must not be an fn section: {flat:?}"
        );
    }

    #[test]
    fn js_if_branch_functions_nest_under_branch_wrappers() {
        // P3-1 (fs.js): `splitRoot` / `nextPart` appear twice at
        // top level, identical and context-free, because the `if` /
        // `else` wrappers are dropped and the branch bodies promote.
        // Round D: the branches are synthetic wrapper parents, so
        // each branch's function nests under its own branch.
        let js = "let splitRoot;\nif (isWindows) {\n  splitRoot = function splitRoot(str) {\n    return str;\n  };\n} else {\n  splitRoot = function splitRoot(str) {\n    return str;\n  };\n}\n";
        let o = outline_treesitter(js, &opts("javascript"));
        check_ok(&o, js);
        assert!(
            !o.sections.iter().any(|s| s.kind == "fn"),
            "splitRoot must not promote to top level: {:?}",
            o.sections
                .iter()
                .map(|s| (s.kind.clone(), s.description.clone()))
                .collect::<Vec<_>>()
        );
        let ifw = o
            .sections
            .iter()
            .find(|s| s.kind == "if")
            .expect("top-level if wrapper");
        assert!(ifw.synthetic, "if wrapper is synthetic");
        assert_eq!((ifw.start_line, ifw.end_line), (2, 10));
        let win = ifw
            .children
            .iter()
            .find(|s| s.kind == "fn")
            .expect("windows splitRoot");
        assert_eq!((win.start_line, win.end_line), (3, 5));
        assert_eq!(win.skipped, vec!["if".to_string()]);
        let elsew = ifw
            .children
            .iter()
            .find(|s| s.kind == "else")
            .expect("else wrapper");
        assert!(elsew.synthetic, "else wrapper is synthetic");
        assert_eq!((elsew.start_line, elsew.end_line), (6, 10));
        let posix = elsew
            .children
            .iter()
            .find(|s| s.kind == "fn")
            .expect("posix splitRoot");
        assert_eq!((posix.start_line, posix.end_line), (7, 9));
        assert_eq!(posix.skipped, vec!["if".to_string(), "else".to_string()]);
        // Exactly one splitRoot per branch, distinct parents.
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let roots: Vec<&&Section> = flat.iter().filter(|s| s.kind == "fn").collect();
        assert_eq!(roots.len(), 2, "exactly two splitRoot sections: {roots:?}");
    }

    #[test]
    fn js_object_literal_members_nest_under_object() {
        // P3-2 (fs.js `module.exports = fs = { … }`): getters and
        // setters inside the object literal promote to top level.
        // Round D: the object literal is a synthetic wrapper parent.
        let js = "module.exports = fs = {\n  get ReadStream() {\n    return null;\n  },\n  set ReadStream(val) {\n  },\n};\n";
        let o = outline_treesitter(js, &opts("javascript"));
        check_ok(&o, js);
        assert!(
            !o.sections.iter().any(|s| s.kind == "method"),
            "getters/setters must not promote to top level: {:?}",
            o.sections
                .iter()
                .map(|s| (s.kind.clone(), s.description.clone()))
                .collect::<Vec<_>>()
        );
        let obj = o
            .sections
            .iter()
            .find(|s| s.kind == "object")
            .expect("object wrapper");
        assert!(obj.synthetic, "object wrapper is synthetic");
        assert_eq!((obj.start_line, obj.end_line), (1, 7));
        assert_eq!(obj.children.len(), 2, "both accessors nest under the object");
        assert!(obj.children.iter().all(|c| c.kind == "method"));
        assert!(
            obj.children.iter().all(|c| c.skipped == vec!["object".to_string()]),
            "accessors record the skipped object: {:?}",
            obj.children.iter().map(|c| c.skipped.clone()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn js_object_define_properties_pairs_nest() {
        // os.js finding #7: `EOL: {` / `devNull: {` — members of
        // the object literal passed to `ObjectDefineProperties` —
        // promote to top level (as `code` gap leaves). Round D:
        // the call and the object literal are synthetic wrappers,
        // so the pairs nest under them instead.
        let js = "ObjectDefineProperties(module.exports, {\n  EOL: {\n    __proto__: null,\n    value: '\\n',\n  },\n\n  devNull: {\n    __proto__: null,\n    value: '/dev/null',\n  },\n});\n";
        let o = outline_treesitter(js, &opts("javascript"));
        check_ok(&o, js);
        // The pairs must not be top-level sections (they were
        // `code` gap leaves); they nest under the call/object.
        assert!(
            !o.sections.iter().any(|s| s.description.starts_with("EOL:")),
            "EOL must not be a top-level section: {:?}",
            o.sections.iter().map(|s| s.description.clone()).collect::<Vec<_>>()
        );
        assert!(
            !o.sections.iter().any(|s| s.description.starts_with("devNull:")),
            "devNull must not be a top-level section"
        );
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let call = o
            .sections
            .iter()
            .find(|s| s.kind == "call")
            .expect("call wrapper");
        assert!(call.synthetic, "call wrapper is synthetic");
        assert_eq!((call.start_line, call.end_line), (1, 11));
        let obj = call
            .children
            .iter()
            .find(|s| s.kind == "object")
            .expect("object wrapper under the call");
        assert!(obj.synthetic, "object wrapper is synthetic");
        let eol = obj
            .children
            .iter()
            .find(|s| s.description.starts_with("EOL:"))
            .expect("EOL nests under the object");
        assert!(eol.synthetic && eol.kind == "object", "EOL is an object wrapper");
        assert_eq!((eol.start_line, eol.end_line), (2, 5));
        let dev = obj
            .children
            .iter()
            .find(|s| s.description.starts_with("devNull:"))
            .expect("devNull nests under the object");
        assert!(dev.synthetic && dev.kind == "object", "devNull is an object wrapper");
        assert_eq!((dev.start_line, dev.end_line), (7, 10));
    }

    #[test]
    fn ruby_top_level_if_block_is_one_wrapper() {
        // Comparison finding #29 (quicksort.rb): the top-level
        // `if $0 == __FILE__` block was split into two top-level
        // code leaves at the blank line, and the bare statement
        // `list = gets.split.map(&:to_i)` was listed as its own
        // top-level section. Round D: the block is one synthetic
        // `if` wrapper covering the whole block; the bare statement
        // is inside its range, not a section of its own.
        let o = outline_fixture("ruby", "top_level_if.rb");
        let src = fixture("ruby", "top_level_if.rb");
        check_ok(&o, &src);
        assert_eq!(o.sections.len(), 2, "method + if wrapper at top level: {:?}", o.sections.iter().map(|s| s.description.clone()).collect::<Vec<_>>());
        let ifw = o
            .sections
            .iter()
            .find(|s| s.kind == "if")
            .expect("top-level if wrapper");
        assert!(ifw.synthetic, "if wrapper is synthetic");
        assert_eq!((ifw.start_line, ifw.end_line), (10, 15));
        assert!(ifw.children.is_empty(), "no qualifying descendants inside the block: {:?}", ifw.children);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert!(
            !flat.iter().any(|s| s.description.contains("list = gets")),
            "bare statement must not be a section: {:?}",
            flat.iter().map(|s| s.description.clone()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn swift_extension_does_not_swallow_trailing_commented_code() {
        // Comparison finding #37 (QuickSort.swift): the extension's
        // range overran its closing brace and swallowed the trailing
        // commented-out test code (P1-3 fold). Round B gated the
        // trailing fold on contiguity: with a blank line between,
        // the comment is its own leaf and the extension ends at its
        // closing brace.
        let src = fixture("swift", "extension_trailing_comment.swift");
        let o = outline_treesitter(
            &src,
            &Tier1Options { show_comments: false, ..opts("swift") },
        );
        check_ok(&o, &src);
        let ext = o
            .sections
            .iter()
            .find(|s| s.description.starts_with("extension Array"))
            .expect("extension section");
        assert_eq!((ext.start_line, ext.end_line), (1, 7), "extension ends at its closing brace");
        let comment = o
            .sections
            .iter()
            .find(|s| s.kind == "comment")
            .expect("trailing comment leaf");
        assert_eq!((comment.start_line, comment.end_line), (9, 14));
    }

    #[test]
    fn lua_anonymous_functions_nest_without_parameter_sections() {
        // P3-4 (quicksort.lua): the outer anonymous function
        // contains the inner one, `quicksort` nests inside that,
        // and the parameter comments never become top-level
        // sections. (Already true after Round C; this locks it in
        // while wrappers land around it.)
        let lua = "return function(choose_pivot)\n\tchoose_pivot = choose_pivot or math.random\n\treturn function(list, less_than)\n\t\tless_than = less_than or function(a, b)\n\t\t\treturn a < b\n\t\tend\n\t\tlocal function quicksort(from, to)\n\t\t\tif from >= to then\n\t\t\t\treturn\n\t\t\tend\n\t\tend\n\t\tquicksort(1, #list)\n\tend\nend\n";
        let o = outline_treesitter(lua, &opts("lua"));
        check_ok(&o, lua);
        assert_eq!(o.sections.len(), 1, "only the outer function at top level: {:?}", o.sections.iter().map(|s| s.description.clone()).collect::<Vec<_>>());
        let outer = &o.sections[0];
        assert_eq!(outer.kind, "fn");
        let inner = outer
            .children
            .iter()
            .find(|s| s.kind == "fn" && s.description.contains("return function(list"))
            .expect("inner fn");
        let qs = inner
            .children
            .iter()
            .find(|s| s.description.contains("quicksort"))
            .expect("quicksort nested under inner");
        assert_eq!(qs.kind, "fn");
        // No gap leaf anywhere: the whole file is functions, so a
        // parameter comment must never tile into a `code` section.
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        assert!(
            !flat.iter().any(|s| s.kind == "code"),
            "no parameter/code section anywhere: {:?}",
            flat.iter().map(|s| (s.kind.clone(), s.description.clone())).collect::<Vec<_>>()
        );
    }

    #[test]
    fn control_flow_wrappers_appear_in_function_bodies() {
        // R17: function bodies contain `for` / `while` / `if`
        // blocks but rrg showed no depth-2 children (d2 output
        // identical to d1). Round D: the control-flow nodes are
        // synthetic wrapper parents, so the bodies gain wrapper
        // children — while `-d1` (the top-level section list) is
        // unchanged: no wrapper ever promotes to top level.
        // TypeScript: nested for/if.
        let ts = "export const bubbleSort = (arr: number[]): number[] => {\n  for (let i = 0; i < arr.length; i++) {\n    for (let j = 0; j < arr.length - 1; j++) {\n      if (arr[j] > arr[j + 1]) {\n        const temp: number = arr[j];\n        arr[j] = arr[j + 1];\n        arr[j + 1] = temp;\n      }\n    }\n  }\n  return arr;\n};\n";
        let o = outline_treesitter(ts, &opts("typescript"));
        check_ok(&o, ts);
        assert_eq!(o.sections.len(), 1, "d1 unchanged: only bubbleSort at top level");
        let f = &o.sections[0];
        assert_eq!(f.kind, "fn");
        let for1 = f
            .children
            .iter()
            .find(|s| s.kind == "for")
            .expect("outer for wrapper");
        assert!(for1.synthetic, "for wrapper is synthetic");
        let for2 = for1
            .children
            .iter()
            .find(|s| s.kind == "for")
            .expect("inner for wrapper");
        let ifw = for2
            .children
            .iter()
            .find(|s| s.kind == "if")
            .expect("if wrapper");
        assert!(ifw.synthetic && ifw.children.is_empty(), "if wrapper is a childless leaf");
        // Julia is profile-only (no tree-sitter grammar is linked:
        // `language_for("julia")` is `None`), so tier-1 wrappers
        // cannot apply to it. The Julia R17 case — `quick_sort.jl`
        // through tier 2 — needs profile control-flow declarations
        // or tier-2 wrapper support, which is out of Round D scope;
        // it is recorded as a remaining limitation (see
        // docs/archive/early-development/ASSUMPTIONS.md). The tier-1 languages below cover the
        // mechanism.
        // PHP: if/foreach.
        let php = "<?php\nfunction quickSort(array $input): array\n{\n    if ($input === []) {\n        return [];\n    }\n    foreach ($input as $value) {\n        $value <= 1 ? $a[] = $value : $b[] = $value;\n    }\n    return $input;\n}\n";
        let o = outline_treesitter(php, &opts("php"));
        check_ok(&o, php);
        assert!(
            !o.sections.iter().any(|s| s.synthetic && s.kind != "code"),
            "no synthetic wrapper at top level: {:?}",
            o.sections.iter().map(|s| (s.kind.clone(), s.synthetic)).collect::<Vec<_>>()
        );
        let f = o
            .sections
            .iter()
            .find(|s| s.kind == "fn")
            .expect("quickSort fn");
        assert!(
            f.children.iter().any(|s| s.kind == "if" && s.synthetic),
            "if wrapper under quickSort"
        );
        assert!(
            f.children.iter().any(|s| s.kind == "for" && s.synthetic),
            "foreach wrapper (kind for) under quickSort: {:?}",
            f.children.iter().map(|s| (s.kind.clone(), s.synthetic)).collect::<Vec<_>>()
        );
        // C++: if.
        let cpp = "void mergeSort(int *arr, int l, int r) {\n    if (l < r) {\n        int m = l + (r - l) / 2;\n        mergeSort(arr, l, m);\n    }\n}\n";
        let o = outline_treesitter(cpp, &opts("cpp"));
        check_ok(&o, cpp);
        assert_eq!(o.sections.len(), 1, "d1 unchanged: only mergeSort at top level");
        let f = &o.sections[0];
        assert!(
            f.children.iter().any(|s| s.kind == "if" && s.synthetic),
            "if wrapper under mergeSort"
        );
    }


    #[test]
    fn single_line_declarations_are_recoverable_members() {
        // Check 1: a single-line function is not a section (spec
        // item 33), but it stays identifiable as a function in the
        // internal representation — as a member with its
        // declaration kind, on the covering gap leaf (top level)
        // or on its parent section (nested). The section kind
        // stays `code`, so default text output is unchanged.
        let src = "package main\n\nfunc main() { println(\"hi\") }\n\nfunc long() {\n\tprintln(\"multi\")\n}\n";
        let o = outline_treesitter(src, &opts("go"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let leaf = flat
            .iter()
            .find(|s| s.start_line == 3)
            .expect("single-line func gap leaf");
        assert_eq!(leaf.kind, "code");
        assert_eq!(leaf.members.len(), 1);
        assert_eq!(leaf.members[0].kind, "fn");
        assert_eq!(leaf.members[0].line, 3);
        // Nested: a single-line method inside an impl is a member
        // of the impl, not a child section, and not invisible.
        let src = "struct Foo;\n\nimpl Foo {\n    fn bar(&self) { println!(\"x\") }\n    fn baz(&self) {\n        println!(\"y\");\n    }\n}\n";
        let o = outline_treesitter(src, &opts("rust"));
        check_ok(&o, src);
        let mut flat = Vec::new();
        flatten(&o.sections, &mut flat);
        let imp = flat.iter().find(|s| s.kind == "impl").expect("impl section");
        assert_eq!(imp.children.len(), 1);
        assert_eq!(imp.children[0].kind, "fn");
        assert_eq!(imp.members.len(), 1);
        assert_eq!(imp.members[0].kind, "fn");
        assert_eq!(imp.members[0].line, 4);
        assert_eq!(imp.members[0].text, "fn bar(&self) { println!(\"x\") }");
    }

}

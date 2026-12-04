//! Fallback syntax highlighting (syntect) for the languages
//! that have no tree-sitter grammar: PowerShell, Julia and
//! HCL (highlighted with the Terraform grammar — see
//! `syntaxes/PROVENANCE.md`).
//!
//! Design points:
//!
//! * Trimmed syntect: no bundled syntaxes, no bundled
//!   themes. The grammars are vendored in `syntaxes/` and
//!   compiled into a binary dump by `build.rs`, so startup
//!   loads a blob (~10 ms) instead of parsing YAML. The
//!   colours are the viewer's own: syntect scopes are mapped
//!   onto the same ten theme groups the tree-sitter engine
//!   paints with (`group_for_scope`), so `theme.toml` applies
//!   to fallback languages exactly as to grammar languages.
//! * The output shape is the tree-sitter engine's:
//!   `FileHighlights`, per-line char spans, so headers,
//!   rendering and the theme machinery cannot tell the two
//!   engines apart.
//! * This engine runs ONCE per file open (and per reload /
//!   save re-read), through `highlight::highlight_with_fallback`.
//!   It deliberately does NOT run in the editor's live
//!   re-highlight path: a whole-file syntect pass over a
//!   3,000-line file measures ~250 ms (3–4× the tree-sitter
//!   engine per line), far over the live path's 125 ms
//!   debounce. Edit sessions in fallback languages therefore
//!   use the Static span provider (at-open spans) — a v1
//!   decision made in `app.rs`, where the live provider is
//!   simply never constructed for these languages.
//! * Markdown is NOT a fallback language, deliberately: its
//!   grammar at bat's pin reaches paragraphs (and with them
//!   most inline markup and fenced code blocks) only through
//!   Sublime's `branch_point`/`branch`/`fail` mechanism,
//!   which syntect 5.3.0 does not implement — it would
//!   silently degrade to headings-and-lists-only colour. See
//!   `syntaxes/PROVENANCE.md`. Markdown renders plain, as
//!   before the fallback existed.

use std::sync::OnceLock;

use syntect::parsing::{ParseState, ScopeStack, SyntaxSet};

use crate::highlight::{FileHighlights, Group, LineSpan};

/// The compiled syntax set, built by `build.rs` from the
/// vendored grammars in `syntaxes/`.
const SYNTAX_DUMP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fallback-syntaxes.bin"));

/// Whether `lang` (an `rrg` language id) is served by this
/// fallback. Grammar languages are never served here, and
/// neither is Markdown (see the module docs).
pub fn supports(lang: &str) -> bool {
    matches!(lang, "powershell" | "julia" | "hcl")
}

/// The syntect syntax name for a fallback language id.
/// `hcl` maps to the Terraform grammar: the dedicated HCL
/// grammar in circulation is an `extends:`-only stub for it,
/// which syntect cannot load (and the Terraform grammar
/// itself declares the `hcl` extension).
fn syntax_name(lang: &str) -> Option<&'static str> {
    Some(match lang {
        "powershell" => "PowerShell",
        "julia" => "Julia",
        "hcl" => "Terraform",
        _ => return None,
    })
}

/// The shared syntax set, loaded from the compiled dump on
/// first use. A dump that somehow fails to load degrades to
/// plain rendering (`None`), never a crash — it is produced
/// by the same syntect version at build time, so this is
/// belt-and-braces only.
fn syntax_set() -> Option<&'static SyntaxSet> {
    static SET: OnceLock<Option<SyntaxSet>> = OnceLock::new();
    SET.get_or_init(|| std::panic::catch_unwind(|| syntect::dumps::from_binary(SYNTAX_DUMP)).ok())
        .as_ref()
}

/// Map one syntect scope (dotted, e.g.
/// `keyword.operator.comparison.powershell`) to a theme
/// group, by prefix. Two prefixes must be checked before
/// their roots: `keyword.operator.*` is Operator, not
/// Keyword, and `variable.other.member.*` is Property, not
/// Variable. Scopes no rule claims (`punctuation.*`,
/// `meta.*`, `markup.*`, …) stay unstyled — the caller walks
/// the scope stack outward until a scope maps, so an
/// unmapped leaf inside a mapped region (a punctuation mark
/// inside a string) still takes the region's group.
pub fn group_for_scope(scope: &str) -> Option<Group> {
    if scope.starts_with("keyword.operator") {
        return Some(Group::Operator);
    }
    if scope.starts_with("variable.other.member") {
        return Some(Group::Property);
    }
    if scope.starts_with("support.function") || scope.starts_with("entity.name.function") {
        return Some(Group::Function);
    }
    if scope.starts_with("storage.type") {
        return Some(Group::Type);
    }
    if scope.starts_with("support.variable") {
        // e.g. PowerShell's automatic variables
        // (`$PSScriptRoot`): the probe over real files showed
        // them landing here, and they are variables.
        return Some(Group::Variable);
    }
    Some(match scope.split('.').next().unwrap_or("") {
        "keyword" => Group::Keyword,
        "string" => Group::String,
        "comment" => Group::Comment,
        "constant" => Group::Constant,
        "variable" => Group::Variable,
        _ => return None,
    })
}

/// The group of a whole scope stack: the innermost scope
/// that maps wins (an interpolated variable inside a string
/// paints as a variable, exactly as the tree-sitter engine's
/// inner captures paint over the enclosing string).
fn group_for_stack(stack: &ScopeStack) -> Option<Group> {
    stack
        .as_slice()
        .iter()
        .rev()
        .find_map(|scope| group_for_scope(&scope.build_string()))
}

/// Highlight one file with the fallback engine. `None` when
/// the language is not a fallback language, the syntax set
/// is unavailable, or the parse fails — the caller renders
/// plain, exactly as for a tree-sitter failure.
pub fn highlight(lang: &str, lines: &[String]) -> Option<FileHighlights> {
    let name = syntax_name(lang)?;
    let set = syntax_set()?;
    let syntax = set.find_syntax_by_name(name)?;
    let mut state = ParseState::new(syntax);
    // The scope stack is the second half of the parse
    // state: `parse_line` returns only the DELTAS against
    // it, so it must be carried across lines exactly like
    // `state` — a line inside a block comment produces no
    // operations at all and is styled purely by the stack
    // it inherits.
    let mut stack = ScopeStack::new();
    let mut out: Vec<Vec<LineSpan>> = Vec::with_capacity(lines.len());
    for line in lines {
        // Sublime grammars match against lines WITH their
        // ending (block comments, here-strings and friends
        // are stateful across lines, carried by `state`);
        // the spans are clipped back to the line's own text.
        let text = format!("{line}\n");
        let ops = state.parse_line(&text, set).ok()?;
        out.push(line_spans(line, &ops, &mut stack));
    }
    Some(FileHighlights { lines: out })
}

/// Resolve one line's parse operations into char spans:
/// walk the operations in order, take the text between
/// consecutive operation offsets under the scope stack as
/// it stood before each operation, and merge neighbouring
/// runs of equal group.
fn line_spans(
    line: &str,
    ops: &[(usize, syntect::parsing::ScopeStackOp)],
    stack: &mut ScopeStack,
) -> Vec<LineSpan> {
    // Byte offset -> char offset for this line, plus the
    // end-of-line sentinel.
    let mut char_of_byte: Vec<(usize, usize)> = Vec::new();
    for (ci, (bi, _)) in line.char_indices().enumerate() {
        char_of_byte.push((bi, ci));
    }
    char_of_byte.push((line.len(), line.chars().count()));
    let to_char = |byte: usize| -> usize {
        let byte = byte.min(line.len());
        match char_of_byte.binary_search_by_key(&byte, |&(b, _)| b) {
            Ok(i) => char_of_byte[i].1,
            // Operation offsets land on char boundaries by
            // construction; if one ever didn't, take the
            // enclosing char's start.
            Err(i) => char_of_byte[i.saturating_sub(1)].1,
        }
    };

    let mut spans: Vec<LineSpan> = Vec::new();
    let mut seg_start = 0usize;
    let mut emit = |spans: &mut Vec<LineSpan>, stack: &ScopeStack, from: usize, to: usize| {
        if from >= to {
            return;
        }
        let Some(group) = group_for_stack(stack) else {
            return;
        };
        let (cs, ce) = (to_char(from), to_char(to));
        if cs >= ce {
            return;
        }
        match spans.last_mut() {
            Some((_, end, g)) if *g == group && *end == cs => *end = ce,
            _ => spans.push((cs, ce, group)),
        }
    };
    for (pos, op) in ops {
        emit(&mut spans, stack, seg_start, *pos);
        stack.apply(op);
        seg_start = *pos;
    }
    emit(&mut spans, stack, seg_start, line.len());
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hl(lang: &str, src: &str) -> FileHighlights {
        let lines: Vec<String> = src.lines().map(str::to_string).collect();
        highlight(lang, &lines).unwrap_or_else(|| panic!("no fallback highlights for {lang}"))
    }

    /// The group painted over the first character of
    /// `needle` on 1-based line `line_no`, if any.
    fn group_at(hl: &FileHighlights, src: &str, line_no: usize, needle: &str) -> Option<Group> {
        let line = src.lines().nth(line_no - 1).unwrap();
        let char_idx = line.find(needle).unwrap();
        let char_idx = line[..char_idx].chars().count();
        hl.line(line_no)
            .iter()
            .find(|&&(s, e, _)| s <= char_idx && char_idx < e)
            .map(|&(_, _, g)| g)
    }

    #[test]
    fn scope_mapping_prefix_rules() {
        // Operator is checked before the keyword root it
        // shares a prefix with.
        assert_eq!(
            group_for_scope("keyword.operator.comparison.powershell"),
            Some(Group::Operator)
        );
        assert_eq!(
            group_for_scope("keyword.control.powershell"),
            Some(Group::Keyword)
        );
        // Property before the variable root.
        assert_eq!(
            group_for_scope("variable.other.member.powershell"),
            Some(Group::Property)
        );
        assert_eq!(
            group_for_scope("variable.other.readwrite.powershell"),
            Some(Group::Variable)
        );
        assert_eq!(
            group_for_scope("support.function.powershell"),
            Some(Group::Function)
        );
        assert_eq!(
            group_for_scope("entity.name.function.powershell"),
            Some(Group::Function)
        );
        assert_eq!(
            group_for_scope("constant.language.powershell"),
            Some(Group::Constant)
        );
        assert_eq!(
            group_for_scope("string.quoted.double.powershell"),
            Some(Group::String)
        );
        assert_eq!(
            group_for_scope("comment.line.powershell"),
            Some(Group::Comment)
        );
        assert_eq!(
            group_for_scope("storage.type.powershell"),
            Some(Group::Type)
        );
        // Unmapped scopes stay unstyled.
        assert_eq!(
            group_for_scope("punctuation.definition.string.begin.powershell"),
            None
        );
        assert_eq!(group_for_scope("meta.function.powershell"), None);
        assert_eq!(group_for_scope("markup.heading.1.markdown"), None);
    }

    #[test]
    fn engine_selection_is_exactly_the_fallback_languages() {
        assert!(supports("powershell"));
        assert!(supports("julia"));
        assert!(supports("hcl"));
        // Grammar languages never engage the fallback, and
        // Markdown is excluded on purpose (module docs).
        assert!(!supports("rust"));
        assert!(!supports("python"));
        assert!(!supports("markdown"));
        let lines = vec!["fn main() {}".to_string()];
        assert!(highlight("rust", &lines).is_none());
        assert!(highlight("markdown", &lines).is_none());
    }

    #[test]
    fn powershell_spans_hit_the_named_groups() {
        let src = "function Get-Thing {\n    # a comment\n    param([string]$Name = \"x\")\n    if ($null -eq $Name) {\n        Write-Output \"hello $Name\"\n    }\n}";
        let h = hl("powershell", src);
        assert_eq!(group_at(&h, src, 2, "#"), Some(Group::Comment));
        assert_eq!(group_at(&h, src, 4, "if"), Some(Group::Keyword));
        assert_eq!(group_at(&h, src, 4, "$null"), Some(Group::Constant));
        assert_eq!(group_at(&h, src, 5, "Write-Output"), Some(Group::Function));
        assert_eq!(group_at(&h, src, 5, "\"hello"), Some(Group::String));
    }

    #[test]
    fn julia_and_terraform_samples_produce_spans() {
        let jl = "function greet(p::Person)\n    println(\"hi\") # greeting\nend";
        let h = hl("julia", jl);
        assert!(h.lines.iter().any(|l| !l.is_empty()), "julia spans: {h:?}");
        assert_eq!(group_at(&h, jl, 2, "#"), Some(Group::Comment));

        let tf =
            "resource \"aws_s3_bucket\" \"data\" {\n  bucket = \"my-bucket\"\n  # a comment\n}";
        let h = hl("hcl", tf);
        assert!(
            h.lines.iter().any(|l| !l.is_empty()),
            "terraform spans: {h:?}"
        );
        assert_eq!(
            group_at(&h, tf, 1, "\"aws_s3_bucket\""),
            Some(Group::String)
        );
        assert_eq!(group_at(&h, tf, 3, "#"), Some(Group::Comment));
    }

    #[test]
    fn powershell_block_comment_and_herestring_carry_across_lines() {
        // Parse state is carried line to line: the middle
        // line of a block comment is a comment even though
        // nothing on it opens one.
        let src = "<# start\nmiddle\nend #>\n$x = 1";
        let h = hl("powershell", src);
        assert_eq!(group_at(&h, src, 2, "middle"), Some(Group::Comment));
    }
}

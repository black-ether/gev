//! Tier 1: tree-sitter extraction (primary tier, ~25 languages).
//!
//! P0: proves ONE grammar works end to end — Rust, via `tree-sitter-rust`.
//! The full node-kind → section mapping, comment attachment, range
//! extension (decorators / closing delimiters), splitting and merging
//! land in P1. Other grammars are added one at a time under the
//! pin-and-verify rule in DECISION.md.

use tree_sitter::{Parser, Tree};

/// Parse Rust source with the tree-sitter Rust grammar.
/// Returns `None` only if the parser cannot be constructed or the
/// language cannot be set — both are bugs, never input-dependent.
/// (tree-sitter never fails on input: unparseable input yields ERROR nodes.)
pub fn parse_rust(source: &str) -> Option<Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .ok()?;
    parser.parse(source, None)
}

/// Count named nodes in the whole tree (recursive walk). Used by the
/// smoke test and, later, by `--stats`.
pub fn count_named_nodes(tree: &Tree) -> usize {
    fn walk(node: tree_sitter::Node, acc: &mut usize) {
        if node.is_named() {
            *acc += 1;
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            walk(child, acc);
        }
    }
    let mut n = 0;
    walk(tree.root_node(), &mut n);
    n
}

/// True if the tree contains at least one named node of the given kind.
pub fn contains_named_kind(tree: &Tree, kind: &str) -> bool {
    fn walk(node: tree_sitter::Node, kind: &str) -> bool {
        if node.is_named() && node.kind() == kind {
            return true;
        }
        let mut cursor = node.walk();
        let found = node.children(&mut cursor).any(|c| walk(c, kind));
        found
    }
    walk(tree.root_node(), kind)
}

/// Outline a Rust file. P1: real implementation.
/// P0: parses (proving the grammar loads) and returns no sections.
pub fn outline_rust(_source: &str) -> Vec<crate::model::Section> {
    // TODO(P1): map node kinds to sections per the spec.
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> String {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/rust/sample.rs");
        std::fs::read_to_string(path).expect("fixture must exist")
    }

    #[test]
    fn rust_grammar_parses_fixture() {
        let src = fixture();
        let tree = parse_rust(&src).expect("parser + language must load");
        let root = tree.root_node();
        assert_eq!(root.kind(), "source_file");
        assert!(!root.has_error(), "fixture must parse without ERROR nodes");
        assert_eq!(root.start_position().row, 0);
    }

    #[test]
    fn rust_grammar_finds_expected_nodes() {
        let src = fixture();
        let tree = parse_rust(&src).expect("parser + language must load");
        let named = count_named_nodes(&tree);
        // Fixture has ~40+ named nodes (use/import, struct, impl, fns...).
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
}

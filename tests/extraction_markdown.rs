//! Regression tests for Module A (Markdown extraction).

use std::fs;
use std::path::PathBuf;

use rrg::extract::{extract_markdown, LineRange, MarkdownHeadingKind, SourceInput};

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/extraction/markdown")
        .join(name);
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

fn titles(doc: &rrg::extract::MarkdownDocument) -> Vec<&str> {
    doc.headings.iter().map(|h| h.title.as_str()).collect()
}

#[test]
fn supplied_sample_preserves_complete_hierarchy_and_fences() {
    let text = fixture("supplied-sample.md");
    let doc = extract_markdown(SourceInput::new(&text));

    assert_eq!(
        titles(&doc),
        vec![
            "Sample doc",
            "Getting started",
            "Configuration",
            "Advanced options",
            "Setext heading",
            "Last section"
        ]
    );
    assert_eq!(doc.suggested_initial_level, Some(2));
    assert_eq!(
        doc.selected_headings(None)
            .iter()
            .map(|h| h.title.as_str())
            .collect::<Vec<_>>(),
        vec![
            "Getting started",
            "Configuration",
            "Setext heading",
            "Last section"
        ]
    );
    // Headings inside the fenced block do not appear anywhere in the
    // complete hierarchy.
    assert!(!titles(&doc)
        .iter()
        .any(|title| title.contains("not a header")));
    assert!(!titles(&doc).iter().any(|title| title.contains("also not")));

    let setext = doc
        .headings
        .iter()
        .find(|h| h.title == "Setext heading")
        .unwrap();
    assert_eq!(setext.kind, MarkdownHeadingKind::Setext);
    assert_eq!(setext.heading_range, LineRange::new(26, 27));
    assert_eq!(setext.section_range, LineRange::new(26, 33));

    let advanced = doc
        .headings
        .iter()
        .find(|h| h.title == "Advanced options")
        .unwrap();
    let configuration = doc
        .headings
        .iter()
        .find(|h| h.title == "Configuration")
        .unwrap();
    assert_eq!(advanced.parent, Some(2));
    assert_eq!(configuration.children, vec![3]);
}

#[test]
fn readme_with_single_h1_suggests_h2_but_keeps_h1() {
    let text = fixture("readme-single-h1.md");
    let doc = extract_markdown(SourceInput::new(&text));

    assert_eq!(doc.suggested_initial_level, Some(2));
    assert_eq!(doc.tree.len(), 1);
    assert_eq!(doc.headings[0].title, "Product Guide");
    assert_eq!(doc.headings[0].children.len(), 3);
    let examples = doc.headings.iter().find(|h| h.title == "Examples").unwrap();
    assert_eq!(examples.parent, Some(usage_index(&doc)));
    assert_eq!(examples.depth, 3);
}

fn usage_index(doc: &rrg::extract::MarkdownDocument) -> usize {
    doc.headings
        .iter()
        .position(|h| h.title == "Usage")
        .unwrap()
}

#[test]
fn supplied_tree_fixture_has_nested_ranges() {
    let text = fixture("supplied-tree.md");
    let doc = extract_markdown(SourceInput::new(&text));
    assert_eq!(doc.tree.len(), 1);
    let guide = &doc.headings[doc.tree[0].heading];
    assert_eq!(guide.title, "Guide");
    assert_eq!(guide.section_range, LineRange::new(1, 35));
    let benchmarks = doc
        .headings
        .iter()
        .find(|h| h.title == "Benchmarks")
        .unwrap();
    assert_eq!(benchmarks.level, 4);
    assert_eq!(benchmarks.depth, 4);
}

#[test]
fn h2_only_and_multiple_h1_documents_pick_useful_levels() {
    let h2 = extract_markdown(SourceInput::new(&fixture("supplied-h2-only.md")));
    assert_eq!(h2.suggested_initial_level, Some(2));
    assert_eq!(h2.tree.len(), 2);

    let h1s = extract_markdown(SourceInput::new(&fixture("supplied-h1s.md")));
    assert_eq!(h1s.suggested_initial_level, Some(1));
    assert_eq!(h1s.selected_headings(None).len(), 3);
}

#[test]
fn malformed_and_incomplete_documents_do_not_invent_headings() {
    let malformed = extract_markdown(SourceInput::new(&fixture("malformed.md")));
    assert_eq!(titles(&malformed), vec!["Real title", "Visible section"]);

    let incomplete = extract_markdown(SourceInput::new(&fixture("incomplete.md")));
    assert!(incomplete.headings.is_empty());
    assert_eq!(incomplete.suggested_initial_level, None);

    let none = extract_markdown(SourceInput::new(&fixture("supplied-no-headers.md")));
    assert!(none.headings.is_empty());
    assert_eq!(none.document_range, None);
}

#[test]
fn explicit_level_is_a_view_not_a_reparse() {
    let text = fixture("supplied-tree.md");
    let doc = extract_markdown(SourceInput::new(&text));
    assert_eq!(doc.headings_at_level(3).len(), 4);
    assert_eq!(doc.selected_headings(Some(4)).len(), 1);
    // The complete hierarchy remains available after selecting a view.
    assert_eq!(doc.headings.len(), 9);
}

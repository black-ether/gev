//! Regression tests for Module B (comment extraction).

use std::fs;
use std::path::{Path, PathBuf};

use rrg::extract::{
    extract_comments, CommentPlacement, CommentRole, LineKind, LineRange, SourceInput,
};

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/extraction/comments")
        .join(name);
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

fn extract_fixture(name: &str) -> rrg::extract::CommentExtraction {
    let text = fixture(name);
    let path = PathBuf::from(name);
    extract_comments(SourceInput::new(&text).with_path(&path))
}

fn candidate_titles(out: &rrg::extract::CommentExtraction) -> Vec<&str> {
    out.section_candidates.iter().map(|c| c.title.as_str()).collect()
}

#[test]
fn supplied_python_fixture_matches_prototype_sections() {
    let out = extract_fixture("supplied-sample_comment.py");
    assert_eq!(
        candidate_titles(&out),
        vec![
            "Sample file for comment_scan.",
            "Load the configuration.",
            "A separator line above does not start a section.",
            "A very long single comment line that goes on and on and on and on and on and..."
        ]
    );
    let ranges: Vec<LineRange> = out.section_candidates.iter().map(|c| c.range).collect();
    // The first range starts at its comment (line 2), not at line 1:
    // the shebang is not attributed to it. The other three ranges
    // match the prototype exactly.
    assert_eq!(
        ranges,
        vec![
            LineRange::new(2, 6),
            LineRange::new(8, 12),
            LineRange::new(14, 19),
            LineRange::new(23, 24)
        ]
    );
}

#[test]
fn supplied_fixtures_produce_expected_candidate_counts() {
    for (name, count) in [
        ("supplied-sample_comment.css", 2),
        ("supplied-sample_comment.js", 3),
        ("supplied-sample_comment.ps1", 3),
        ("supplied-sample_comment.rs", 3),
        ("supplied-sample_comment.sql", 2),
        ("supplied-sample_comment.tex", 2),
        ("supplied-sample_comment_haskell.hs", 2),
        ("supplied-sample_comment_julia.jl", 2),
        ("supplied-sample_comment_matlab.m", 3),
        ("supplied-sample_comment_merge.py", 4),
        ("supplied-sample_comment_ruby.rb", 2),
        ("supplied-sample_comment_tree.py", 6),
        ("supplied-sample_no_comments.py", 0),
    ] {
        let out = extract_fixture(name);
        assert_eq!(out.section_candidates.len(), count, "{name}");
        assert!(out.supported, "{name}");
    }
}

#[test]
fn leading_code_is_reported_separately_not_attributed() {
    // Corrected prototype behaviour: comment_scan.py starts the first
    // section at line 1 in both of these fixtures.
    let out = extract_fixture("supplied-sample_leading_code.py");
    assert_eq!(out.section_candidates[0].range.start, 3);
    assert_eq!(out.leading_code_range, Some(LineRange::new(1, 1)));

    let out = extract_fixture("supplied-sample_indented_first.py");
    assert_eq!(out.section_candidates[0].range.start, 2);
    assert_eq!(out.leading_code_range, Some(LineRange::new(1, 1)));
    assert_eq!(out.section_candidates[0].indent, 4);
}

#[test]
fn strings_heredocs_and_templates_do_not_leak_comments() {
    let out = extract_fixture("strings-and-literals.py");
    assert_eq!(candidate_titles(&out), vec!["Real section"]);
    assert_eq!(out.lines[3].kind, LineKind::Code, "docstring line is code");
    assert_eq!(out.lines[4].kind, LineKind::Code, "marker text inside docstring");

    let out = extract_fixture("heredoc.sh");
    assert_eq!(candidate_titles(&out), vec!["Real section"]);
    assert_eq!(out.lines[2].kind, LineKind::Code, "heredoc content is code");

    let out = extract_fixture("template.js");
    assert_eq!(candidate_titles(&out), vec!["Real section"]);
    assert_eq!(out.lines[0].kind, LineKind::Code, "// inside a template literal");
    assert!(out.fragments.iter().any(|f| f.placement == CommentPlacement::Trailing));
}

#[test]
fn classification_roles_distinguish_comment_kinds() {
    let out = extract_fixture("classification.rs");
    let license = &out.blocks[0];
    assert!(license.roles.contains(&CommentRole::LicenseHeader));
    assert!(license.roles.contains(&CommentRole::FileHeader));

    let doc = out.blocks.iter().find(|b| b.range.start == 4).unwrap();
    assert!(doc.roles.contains(&CommentRole::DeclarationDocumentation));

    let disabled = out.blocks.iter().find(|b| b.range.start == 11).unwrap();
    assert!(disabled.roles.contains(&CommentRole::CommentedOutCode));

    assert!(out
        .fragments
        .iter()
        .any(|f| f.placement == CommentPlacement::Trailing
            && f.roles.contains(&CommentRole::InlineExplanatory)));
}

#[test]
fn association_stops_at_a_dedent_boundary() {
    let out = extract_fixture("dedent-stop.py");
    assert_eq!(out.section_candidates.len(), 1);
    let candidate = &out.section_candidates[0];
    assert_eq!(candidate.range, LineRange::new(2, 4));
    assert_eq!(candidate.following_code_range, Some(LineRange::new(3, 4)));
    // The top-level call after the function is not associated.
    assert!(out.unassociated_code_ranges.contains(&LineRange::new(6, 6)));
    assert_eq!(out.leading_code_range, Some(LineRange::new(1, 1)));
}

#[test]
fn final_comment_without_following_code_is_its_own_candidate() {
    let out = extract_fixture("final-comment.py");
    assert_eq!(out.section_candidates.len(), 1);
    assert_eq!(out.section_candidates[0].range, LineRange::new(3, 3));
    assert_eq!(out.section_candidates[0].following_code_range, None);
}

#[test]
fn original_comment_text_is_preserved() {
    let text = "#   Keep   the   spacing\nx = 1\n";
    let out = extract_comments(SourceInput::new(text).with_language("python"));
    assert_eq!(out.fragments[0].raw_text, "#   Keep   the   spacing");
    assert_eq!(out.blocks[0].text_lines, vec!["Keep   the   spacing".to_string()]);
}

#[test]
fn unsupported_language_is_explicit() {
    let out = extract_comments(
        SourceInput::new("x = 1\n").with_path(Path::new("file.klingon")),
    );
    assert!(!out.supported);
    assert!(out.blocks.is_empty());
}

//! Regression tests for Module C (comment statistics), computed
//! from Module B's lexing.

use std::fs;
use std::path::PathBuf;

use rrg::extract::{comment_statistics, extract_comment_statistics, extract_comments, SourceInput};

fn fixture(name: &str) -> (String, PathBuf) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/extraction/comments")
        .join(name);
    let text = fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    (text, path)
}

#[test]
fn supplied_python_fixture_counts() {
    // Hand-counted from the fixture: 24 lines = 5 code + 1 mixed +
    // 11 comment + 7 blank.
    let (text, path) = fixture("supplied-sample_comment.py");
    let stats = extract_comment_statistics(SourceInput::new(&text).with_path(&path));
    assert_eq!(stats.total_lines, 24);
    assert_eq!(stats.code_lines, 5);
    assert_eq!(stats.mixed_lines, 1);
    assert_eq!(stats.comment_lines, 11);
    assert_eq!(stats.blank_lines, 7);
    assert!((stats.comment_percentage - 11.0 / 24.0).abs() < 1e-12);
    assert_eq!(stats.standalone_block_count, 6);
    assert_eq!(stats.section_candidate_count, 4);
    assert_eq!(stats.structured_section_marker_count, 1);
    assert_eq!(stats.distribution.comment_lines_by_quarter, [3, 2, 4, 2]);
}

#[test]
fn statistics_reuse_the_same_extraction() {
    let (text, path) = fixture("supplied-sample_comment_tree.py");
    let extraction = extract_comments(SourceInput::new(&text).with_path(&path));
    let via_reuse = comment_statistics(&extraction);
    let via_convenience = extract_comment_statistics(SourceInput::new(&text).with_path(&path));
    assert_eq!(via_reuse, via_convenience);
    assert_eq!(via_reuse.section_candidate_count, 6);
}

#[test]
fn no_comments_file_is_all_code_and_blank() {
    let (text, path) = fixture("supplied-sample_no_comments.py");
    let stats = extract_comment_statistics(SourceInput::new(&text).with_path(&path));
    assert_eq!(stats.comment_lines, 0);
    assert_eq!(stats.comment_percentage, 0.0);
    assert_eq!(stats.standalone_block_count, 0);
    // The two trailing comments make two mixed lines, not comment lines.
    assert_eq!(stats.mixed_lines, 2);
}

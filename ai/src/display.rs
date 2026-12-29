//! Display-only text reflow helpers. Data paths (recording and provider
//! replay) keep their original bytes; only presentation uses these.

/// Split reasoning text into reflow paragraphs: a single newline between
/// non-blank lines collapses to a space, while a blank line starts a new
/// paragraph. Internal whitespace on each line is preserved.
pub fn reasoning_paragraphs(text: &str) -> Vec<String> {
    let mut paragraphs = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let flush = |current: &mut Vec<&str>, paragraphs: &mut Vec<String>| {
        if !current.is_empty() {
            paragraphs.push(current.join(" "));
            current.clear();
        }
    };
    for raw_line in text.split('\n') {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut current, &mut paragraphs);
        } else {
            current.push(trimmed);
        }
    }
    flush(&mut current, &mut paragraphs);
    paragraphs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasoning_paragraphs_collapse_newline_per_token_and_keep_blank_breaks() {
        let tokens = "Let\nme\nthink.\n\nNext\nparagraph";
        assert_eq!(
            reasoning_paragraphs(tokens),
            vec!["Let me think.".to_string(), "Next paragraph".to_string()]
        );
        assert_eq!(
            reasoning_paragraphs("line one\nline two\n\n\nsecond paragraph\n"),
            vec!["line one line two".to_string(), "second paragraph".to_string()]
        );
    }
}

//! Tier 3: generic fallback — must never print nothing for a non-empty
//! text file.
//!
//! Indentation tree + blank-line paragraphs + headings. Applies to every
//! language with no grammar and no profile, and to plain text.
//! Enforces the partition guarantee directly: every non-blank line lands
//! in exactly one leaf section.
//!
//! P0: stub. P1 implements the indentation/paragraph builder.

/// Outline any text generically. P1: real implementation.
pub fn outline_generic(_source: &str) -> Vec<crate::model::Section> {
    // TODO(P1): indentation tree, blank-line paragraphs, headings.
    Vec::new()
}

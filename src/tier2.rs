//! Tier 2: data-driven TOML profiles.
//!
//! Languages without a tree-sitter grammar (or where the grammar will not
//! build) get a profile: regexes / anchor patterns per section kind, plus
//! comment syntax and nesting rules. Profiles live in `profiles/*.toml`
//! (P1 creates the directory and the first profiles).
//!
//! P0: stub. P1 implements profile loading (`toml` crate) and the
//! profile-driven section builder on top of the common model.

/// Outline a file using a TOML profile. P1: real implementation.
pub fn outline_with_profile(_source: &str, _profile_toml: &str) -> Vec<crate::model::Section> {
    // TODO(P1): parse profile, apply patterns, build sections.
    Vec::new()
}

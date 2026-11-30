//! Language detection: extension / shebang / content sniffing.
//!
//! P0: stub. P1 implements detection and maps languages to tiers
//! (tree-sitter grammar available? profile exists? else generic).

use crate::model::Tier;

/// What we know about a file's language after detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    /// Canonical language name, e.g. `rust`, `python`, `unknown`.
    pub lang: String,
    /// Tier that will handle this language under `--tier auto`.
    pub tier: Tier,
}

/// Detect the language of `path` from its extension (and later: shebang,
/// content). Returns `unknown` / generic when nothing matches.
pub fn detect(_path: &str) -> Detected {
    // TODO(P1): extension table, shebang sniffing, content fallback.
    Detected { lang: "unknown".to_string(), tier: Tier::Generic }
}

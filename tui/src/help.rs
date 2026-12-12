//! The `gev-editor --help` page: usage, key bindings, config
//! files, and the supported-language lists.
//!
//! The language lists are the one part of the page that
//! could silently rot, so they are not free-standing
//! prose: `classify` runs every id in `CANDIDATES`
//! through the real registries — `rrg::tier1::has_grammar`
//! intersected with gev's own highlight queries for the
//! tree-sitter group, `rrg::tier2`'s embedded profiles
//! for the profile group, `crate::fallback::supports`
//! for the syntect group — and the page is rendered from
//! the result. `CANDIDATES` is the canonical id list
//! from `rrg::detect`'s tables; the tests pin every
//! candidate to `rrg::detect::lookup_lang` and pin each
//! group's exact membership, so a registry change that
//! alters the classification fails the suite instead of
//! quietly making the page lie. (A brand-new id added to
//! `rrg::detect` still has to be added to `CANDIDATES`
//! by hand — the library exposes no enumeration to catch
//! that direction.)

use crate::{fallback, highlight};

/// The terse usage text: printed to stderr (with a
/// pointer at `--help`) on a usage error, and embedded
/// verbatim at the top of the help page.
pub const USAGE: &str =
    "usage: gev-editor [--dump] [--compact] <file>\n       gev-editor new [--compact] <path>";

/// Every canonical language id `rrg::detect` knows, in
/// display order: the tree-sitter ids first (in
/// `rrg::tier1::language_for`'s order), then the
/// profile-only ids (alphabetical), then the remaining
/// known formats. Aliases appear by their canonical id
/// only (`terraform` resolves to `hcl`, so it is listed
/// once, as `hcl`).
#[rustfmt::skip]
const CANDIDATES: &[&str] = &[
    // Tree-sitter tier (grammar + highlight query).
    "rust", "python", "javascript", "typescript", "tsx", "go", "c", "cpp", "java", "csharp",
    "ruby", "php", "swift", "scala", "haskell", "lua", "r", "shell", "zig", "dart", "elixir",
    "erlang", "css", "html",
    // Carried by the embedded profiles, no linked
    // grammar (alphabetical): three are grammar-planned
    // in `rrg::detect` but unlinked (clojure, kotlin,
    // perl); the rest are profile-only by design.
    "clojure", "dockerfile", "hcl", "julia", "kotlin", "make", "perl", "powershell", "protobuf",
    // Known formats with neither grammar nor profile:
    // the generic outline.
    "json", "yaml", "toml", "markdown", "sql", "xml", "ini", "cmake", "text", "graphql", "scss",
    "less",
];

/// The display order for the syntect fallback line (the
/// classification itself comes from
/// `fallback::supports`; this only orders it). A test
/// pins this list to the classified set.
const FALLBACK_DISPLAY: &[&str] = &["powershell", "julia", "hcl", "markdown"];

/// The candidate ids, classified against the live
/// registries. An id lands in exactly one of
/// `treesitter` / `profile` / `generic`, and
/// independently in `fallback` when the syntect engine
/// colours it.
struct LangGroups {
    treesitter: Vec<&'static str>,
    profile: Vec<&'static str>,
    generic: Vec<&'static str>,
    fallback: Vec<&'static str>,
}

fn classify() -> LangGroups {
    let profiles = rrg::tier2::embedded_profiles();
    let mut groups = LangGroups {
        treesitter: Vec::new(),
        profile: Vec::new(),
        generic: Vec::new(),
        fallback: Vec::new(),
    };
    for &id in CANDIDATES {
        if rrg::tier1::has_grammar(id) && highlight::supports(id) {
            groups.treesitter.push(id);
        } else if profiles.has_profile(id) {
            groups.profile.push(id);
        } else {
            groups.generic.push(id);
        }
        if fallback::supports(id) {
            groups.fallback.push(id);
        }
    }
    groups
}

/// Join `ids` with ", ", wrapped at `width` columns with
/// continuation lines aligned under `indent` (the comma
/// stays at the end of the broken line).
fn wrap_ids(ids: &[&str], indent: &str, width: usize) -> String {
    let mut out = String::from(indent);
    let mut col = indent.len();
    for (i, id) in ids.iter().enumerate() {
        if i == 0 {
            out.push_str(id);
            col += id.len();
        } else if col + 2 + id.len() > width {
            out.push_str(",\n");
            out.push_str(indent);
            out.push_str(id);
            col = indent.len() + id.len();
        } else {
            out.push_str(", ");
            out.push_str(id);
            col += 2 + id.len();
        }
    }
    out
}

/// The full `--help` page (stdout, exit 0 from the
/// caller). Kept terminal-friendly: the tests hold it to
/// 45 lines.
pub fn help_text() -> String {
    let groups = classify();
    let mut out = String::new();
    out.push_str("gev — inline, clickable outline viewer for rrg\n\n");
    out.push_str(USAGE);
    out.push_str(
        "\n\n  gev-editor <file>       open the file's outline in the viewer
  gev-editor new <path>   create a new file and open it in edit mode
                            (an existing path opens as a normal view)
  gev-editor --dump <file>  print the collapsed outline as text, then exit
  --compact                 hide root lines — lines in no top-level
                            section; the c key toggles it live

keys — view:
  ↑/↓ move    ←/→ fold / unfold one level    mouse click / wheel
  Enter edit section    c compact    m comments    t theme preset
  / find    n / N next / previous match    a ask AI    q / Esc quit
  mouse drag selects rendered text; Ctrl+C copies the selection
  double-click selects a line or section    Shift+click / Shift+↑/↓ extends
  Ctrl+A selects the file    Delete / Backspace opens a deletion draft

keys — AI panel:  Enter ask    Ctrl+P switch provider / model    Esc close

keys — edit:
  Ctrl+S save and stay    Ctrl+Z undo    Ctrl+Shift+Z / Ctrl+Y redo
  Esc discard (asks first when dirty)    Ctrl+F find in this section
  Ctrl+C copy    Ctrl+X cut    Shift+arrows extend the selection
  Ctrl+A select all    Ctrl+Backspace delete previous word

config:
  ~/.config/gev/theme.toml  Custom theme (docs/tui/THEME.md)
  ~/.config/gev/state.toml  saved view and AI choices
  ~/.config/gev/ai.toml     AI providers (docs/tui/AI.md)

languages:
  tree-sitter outline + colour:
",
    );
    out.push_str(&wrap_ids(&groups.treesitter, "    ", 76));
    out.push_str("\n  profile outline:\n");
    out.push_str(&wrap_ids(&groups.profile, "    ", 76));
    out.push_str("\n  generic outline:\n");
    out.push_str(&wrap_ids(&groups.generic, "    ", 76));
    out.push_str(" — and anything unrecognised\n  fallback colour (syntect): ");
    let fallback_display: Vec<String> = FALLBACK_DISPLAY
        .iter()
        .filter(|id| groups.fallback.contains(id))
        .map(|id| {
            if *id == "hcl" {
                "hcl (Terraform)".to_string()
            } else {
                id.to_string()
            }
        })
        .collect();
    out.push_str(&fallback_display.join(", "));
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_candidate_is_an_id_detect_knows() {
        // Ties CANDIDATES to the detection registry: an id
        // renamed or dropped there fails here, not on the
        // rendered page.
        for &id in CANDIDATES {
            assert!(rrg::detect::lookup_lang(id).is_some(), "unknown id: {id}");
        }
    }

    #[test]
    fn grammar_and_highlight_registries_agree() {
        // The tree-sitter group is the intersection of the
        // two; if they ever diverge, some language would
        // silently drop off the page's first list.
        for &id in CANDIDATES {
            assert_eq!(
                rrg::tier1::has_grammar(id),
                highlight::supports(id),
                "registry divergence on {id}"
            );
        }
    }

    #[test]
    fn classification_is_exactly_the_expected_groups() {
        let groups = classify();
        assert_eq!(
            groups.treesitter,
            vec![
                "rust",
                "python",
                "javascript",
                "typescript",
                "tsx",
                "go",
                "c",
                "cpp",
                "java",
                "csharp",
                "ruby",
                "php",
                "swift",
                "scala",
                "haskell",
                "lua",
                "r",
                "shell",
                "zig",
                "dart",
                "elixir",
                "erlang",
                "css",
                "html"
            ]
        );
        assert_eq!(
            groups.profile,
            vec![
                "clojure",
                "dockerfile",
                "hcl",
                "julia",
                "kotlin",
                "make",
                "perl",
                "powershell",
                "protobuf"
            ]
        );
        assert_eq!(
            groups.generic,
            vec![
                "json", "yaml", "toml", "markdown", "sql", "xml", "ini", "cmake", "text",
                "graphql", "scss", "less"
            ]
        );
        // The fallback display order names exactly the
        // classified set.
        let mut classified = groups.fallback.clone();
        classified.sort_unstable();
        let mut display = FALLBACK_DISPLAY.to_vec();
        display.sort_unstable();
        assert_eq!(classified, display);
    }

    #[test]
    fn help_page_covers_every_candidate_and_stays_short() {
        let page = help_text();
        for &id in CANDIDATES {
            assert!(page.contains(id), "help page omits {id}");
        }
        assert!(page.contains("usage: gev-editor"));
        assert!(page.contains("~/.config/gev/theme.toml"));
        assert!(page.contains("~/.config/gev/state.toml"));
        assert!(
            page.lines().count() <= 45,
            "help page grew to {} lines",
            page.lines().count()
        );
    }
}

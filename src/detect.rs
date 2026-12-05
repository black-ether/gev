//! Language detection: extension, then filename, then shebang, then
//! light content sniffing. Unknown means tier 3 (generic).
//!
//! P1 classifies each known language by its *planned* tier so P2/P3
//! can hook tiers in:
//! * [`LangKind::Grammar`] — a tree-sitter grammar is planned/linked
//!   (only Rust is actually linked in P1; the rest land in P2).
//! * [`LangKind::ProfileOnly`] — data/config/markup formats handled
//!   by TOML profiles (P3), never by a grammar.
//! * [`LangKind::Unknown`] — no classification; generic tier.
//!
//! Under `--tier auto` P2 uses the tree-sitter tier for languages
//! with a linked grammar (see `tier1::has_grammar`) and the generic
//! tier otherwise; `Detected.tier` records that, while `kind`
//! records the planned class.

use crate::model::Tier;

/// What we know about a file's language after detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    /// Canonical language name, e.g. `rust`, `python`, `unknown`.
    pub lang: String,
    /// Planned tier class for this language.
    pub kind: LangKind,
    /// Tier that will handle this language under `--tier auto` *now*
    /// (P1: always generic; P2/P3 change this per language).
    pub tier: Tier,
}

/// Planned tier class for a language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LangKind {
    /// A tree-sitter grammar is planned (Rust is linked in P1).
    Grammar,
    /// Handled by a TOML profile, never by a grammar.
    ProfileOnly,
    /// No classification known.
    Unknown,
}

fn detected(lang: &str, kind: LangKind) -> Detected {
    // P3: the tier a language gets under `--tier auto` is the
    // tree-sitter tier when a grammar is linked for it, the profile
    // tier when a TOML profile exists for it, else the generic tier.
    let tier = if crate::tier1::has_grammar(lang) {
        Tier::Treesitter
    } else if crate::tier2::embedded_profiles().has_profile(lang) {
        Tier::Profile
    } else {
        Tier::Generic
    };
    Detected { lang: lang.to_string(), kind, tier }
}

/// Look up a canonical language id (as used by `--lang`) in the table.
pub fn lookup_lang(name: &str) -> Option<(&'static str, LangKind)> {
    let n = name.trim().to_lowercase();
    let kind = match n.as_str() {
        "rust" | "python" | "javascript" | "typescript" | "tsx" | "go" | "c" | "cpp"
        | "java" | "csharp" | "ruby" | "php" | "swift" | "kotlin" | "scala" | "haskell"
        | "lua" | "perl" | "r" | "shell" | "zig" | "dart" | "elixir" | "erlang"
        | "clojure" | "css" | "html" => {
            LangKind::Grammar
        }
        "json" | "yaml" | "toml" | "markdown" | "sql" | "make" | "xml"
        | "ini" | "dockerfile" | "cmake" | "text" | "julia" | "hcl" | "terraform"
        | "protobuf" | "graphql" | "powershell" | "scss" | "less" => LangKind::ProfileOnly,
        _ => return None,
    };
    // Canonical id is the input itself (already lowercased, matches the
    // table keys above); keep the static spelling for the few aliases.
    let canonical: &'static str = match n.as_str() {
        "rust" => "rust",
        "python" => "python",
        "javascript" => "javascript",
        "typescript" => "typescript",
        "tsx" => "tsx",
        "go" => "go",
        "c" => "c",
        "cpp" => "cpp",
        "java" => "java",
        "csharp" => "csharp",
        "ruby" => "ruby",
        "php" => "php",
        "swift" => "swift",
        "kotlin" => "kotlin",
        "scala" => "scala",
        "haskell" => "haskell",
        "lua" => "lua",
        "perl" => "perl",
        "r" => "r",
        "shell" => "shell",
        "zig" => "zig",
        "dart" => "dart",
        "elixir" => "elixir",
        "erlang" => "erlang",
        "clojure" => "clojure",
        "json" => "json",
        "yaml" => "yaml",
        "toml" => "toml",
        "markdown" => "markdown",
        "sql" => "sql",
        "html" => "html",
        "css" => "css",
        "scss" => "scss",
        "less" => "less",
        "make" => "make",
        "xml" => "xml",
        "ini" => "ini",
        "dockerfile" => "dockerfile",
        "cmake" => "cmake",
        "text" => "text",
        "julia" => "julia",
        "terraform" => "hcl",
        "hcl" => "hcl",
        "protobuf" => "protobuf",
        "graphql" => "graphql",
        "powershell" => "powershell",
        _ => unreachable!(),
    };
    Some((canonical, kind))
}

/// Resolve a `--lang NAME` override. Known names map to their
/// classification; an unknown name is kept verbatim (lowercased) as
/// the language label with kind `Unknown` — the generic tier handles
/// it either way.
pub fn from_name(name: &str) -> Detected {
    match lookup_lang(name) {
        Some((lang, kind)) => detected(lang, kind),
        None => detected(&name.trim().to_lowercase(), LangKind::Unknown),
    }
}

/// Extension table: (extension, language, kind).
fn from_extension(ext: &str) -> Option<Detected> {
    let (lang, kind) = match ext {
        "rs" => ("rust", LangKind::Grammar),
        "py" | "pyi" | "pyw" => ("python", LangKind::Grammar),
        "js" | "mjs" | "cjs" | "jsx" => ("javascript", LangKind::Grammar),
        "ts" | "mts" | "cts" => ("typescript", LangKind::Grammar),
        "tsx" => ("tsx", LangKind::Grammar),
        "go" => ("go", LangKind::Grammar),
        "c" | "h" => ("c", LangKind::Grammar),
        "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => ("cpp", LangKind::Grammar),
        "java" => ("java", LangKind::Grammar),
        "cs" => ("csharp", LangKind::Grammar),
        "rb" | "rake" | "gemspec" => ("ruby", LangKind::Grammar),
        "php" => ("php", LangKind::Grammar),
        "swift" => ("swift", LangKind::Grammar),
        "kt" | "kts" => ("kotlin", LangKind::Grammar),
        "scala" | "sc" => ("scala", LangKind::Grammar),
        "hs" | "lhs" => ("haskell", LangKind::Grammar),
        "lua" => ("lua", LangKind::Grammar),
        "pl" | "pm" => ("perl", LangKind::Grammar),
        "r" => ("r", LangKind::Grammar),
        "sh" | "bash" | "zsh" | "fish" => ("shell", LangKind::Grammar),
        "zig" => ("zig", LangKind::Grammar),
        "dart" => ("dart", LangKind::Grammar),
        "ex" | "exs" => ("elixir", LangKind::Grammar),
        "erl" | "hrl" => ("erlang", LangKind::Grammar),
        "clj" | "cljs" | "edn" => ("clojure", LangKind::Grammar),
        "jl" => ("julia", LangKind::ProfileOnly),
        "tf" | "tfvars" | "hcl" => ("hcl", LangKind::ProfileOnly),
        "proto" => ("protobuf", LangKind::ProfileOnly),
        "graphql" | "gql" => ("graphql", LangKind::ProfileOnly),
        "json" | "jsonc" | "ipynb" => ("json", LangKind::ProfileOnly),
        "ps1" | "psm1" | "psd1" => ("powershell", LangKind::ProfileOnly),
        "yaml" | "yml" => ("yaml", LangKind::ProfileOnly),
        "toml" => ("toml", LangKind::ProfileOnly),
        "md" | "markdown" => ("markdown", LangKind::ProfileOnly),
        "sql" => ("sql", LangKind::ProfileOnly),
        "html" | "htm" => ("html", LangKind::Grammar),
        "css" => ("css", LangKind::Grammar),
        // Deliberate (2026-12-05): `.scss`/`.less` keep their own
        // ids and stay on the generic tier. They used to detect as
        // `css`; now that `css` links a grammar, folding them into
        // it would silently parse SCSS/LESS with a plain-CSS
        // grammar (error regions on `$variables`/`@mixin`). The
        // ride-along is Jojo's decision, not made yet.
        "scss" => ("scss", LangKind::ProfileOnly),
        "less" => ("less", LangKind::ProfileOnly),
        "mk" | "mak" => ("make", LangKind::ProfileOnly),
        "xml" => ("xml", LangKind::ProfileOnly),
        "ini" | "cfg" | "conf" => ("ini", LangKind::ProfileOnly),
        "txt" => ("text", LangKind::ProfileOnly),
        _ => return None,
    };
    Some(detected(lang, kind))
}

/// Filename table (checked when no extension matches, or for names
/// like `Makefile` that carry no extension).
fn from_filename(name: &str) -> Option<Detected> {
    let lower = name.to_lowercase();
    let (lang, kind) = match lower.as_str() {
        "makefile" | "gnumakefile" => ("make", LangKind::ProfileOnly),
        "dockerfile" | "containerfile" => ("dockerfile", LangKind::ProfileOnly),
        "cmakelists.txt" => ("cmake", LangKind::ProfileOnly),
        "gemfile" | "rakefile" | "vagrantfile" | "brewfile" => ("ruby", LangKind::Grammar),
        "go.mod" | "go.sum" => ("go", LangKind::Grammar),
        _ => return None,
    };
    Some(detected(lang, kind))
}

/// Shebang interpreter -> language. `python3.12` and `/usr/bin/env`
/// wrappers are handled; the version suffix is ignored.
fn shebang_lang(first_line: &str) -> Option<Detected> {
    let line = first_line.strip_prefix("#!")?.trim();
    if line.is_empty() {
        return None;
    }
    let mut parts = line.split_whitespace();
    let mut prog = parts.next()?;
    if prog.ends_with("env") {
        // `#!/usr/bin/env python3 ...`: the interpreter is the next arg.
        // Skip env flags such as `-S`.
        for arg in parts.by_ref() {
            if !arg.starts_with('-') {
                prog = arg;
                break;
            }
        }
        if prog.ends_with("env") {
            return None;
        }
    }
    let base = prog.rsplit('/').next().unwrap_or(prog);
    let (lang, kind) = match base {
        b if b.starts_with("python") => ("python", LangKind::Grammar),
        b if b.starts_with("node") => ("javascript", LangKind::Grammar),
        b if b.starts_with("deno") => ("typescript", LangKind::Grammar),
        b if b.starts_with("ruby") => ("ruby", LangKind::Grammar),
        b if b.starts_with("perl") => ("perl", LangKind::Grammar),
        b if b.starts_with("julia") => ("julia", LangKind::ProfileOnly),
        b if b.starts_with("php") => ("php", LangKind::Grammar),
        b if b.starts_with("lua") => ("lua", LangKind::Grammar),
        b if b.starts_with("Rscript") => ("r", LangKind::Grammar),
        "bash" | "sh" | "zsh" | "fish" | "dash" => ("shell", LangKind::Grammar),
        _ => return None,
    };
    Some(detected(lang, kind))
}

/// Light content sniff, only when extension/filename/shebang fail:
/// XML declaration, HTML doctype, whole-file JSON, YAML `key:` lines.
fn sniff_content(content: &str) -> Detected {
    let trimmed = content.trim_start();
    if trimmed.starts_with("<?xml") {
        return detected("xml", LangKind::ProfileOnly);
    }
    if trimmed.starts_with("<!DOCTYPE html") || trimmed.starts_with("<html") {
        return detected("html", LangKind::Grammar);
    }
    if serde_json::from_str::<serde_json::Value>(content.trim()).is_ok() {
        return detected("json", LangKind::ProfileOnly);
    }
    let mut key_lines = 0;
    for line in content.lines().take(30) {
        let t = line.trim_start();
        if t.is_empty() || t.starts_with('#') || t.starts_with('-') {
            continue;
        }
        // `word:` or `word-word:` at line start.
        let mut chars = t.chars();
        let first_ok = chars.next().map(|c| c.is_ascii_alphabetic() || c == '_').unwrap_or(false);
        if !first_ok {
            continue;
        }
        let mut seen_colon = false;
        for c in chars {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                continue;
            }
            if c == ':' {
                seen_colon = true;
            }
            break;
        }
        if seen_colon {
            key_lines += 1;
            if key_lines >= 2 {
                return detected("yaml", LangKind::ProfileOnly);
            }
        }
    }
    detected("unknown", LangKind::Unknown)
}

/// Detect the language of `path` from its extension (and filename).
/// Returns `unknown` / generic when nothing matches.
pub fn detect(path: &str) -> Detected {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    if let Some(d) = from_filename(file_name) {
        return d;
    }
    if let Some(ext) = file_name.rsplit('.').next() {
        if ext != file_name {
            if let Some(d) = from_extension(&ext.to_lowercase()) {
                return d;
            }
        }
    }
    detected("unknown", LangKind::Unknown)
}

/// Full detection: extension, then filename, then shebang, then
/// light content sniff. `content` is the file's decoded text.
pub fn detect_with_content(path: &str, content: &str) -> Detected {
    let by_path = detect(path);
    if by_path.lang != "unknown" {
        return by_path;
    }
    if let Some(first) = content.lines().next() {
        if let Some(d) = shebang_lang(first) {
            return d;
        }
    }
    sniff_content(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_table_covers_tier1_languages() {
        let cases = [
            ("a.rs", "rust", LangKind::Grammar),
            ("a.py", "python", LangKind::Grammar),
            ("a.js", "javascript", LangKind::Grammar),
            ("a.ts", "typescript", LangKind::Grammar),
            ("a.tsx", "tsx", LangKind::Grammar),
            ("a.go", "go", LangKind::Grammar),
            ("a.c", "c", LangKind::Grammar),
            ("a.cpp", "cpp", LangKind::Grammar),
            ("a.java", "java", LangKind::Grammar),
            ("a.cs", "csharp", LangKind::Grammar),
            ("a.rb", "ruby", LangKind::Grammar),
            ("a.php", "php", LangKind::Grammar),
            ("a.swift", "swift", LangKind::Grammar),
            ("a.kt", "kotlin", LangKind::Grammar),
            ("a.scala", "scala", LangKind::Grammar),
            ("a.hs", "haskell", LangKind::Grammar),
            ("a.lua", "lua", LangKind::Grammar),
            ("a.pl", "perl", LangKind::Grammar),
            ("a.sh", "shell", LangKind::Grammar),
            ("a.zig", "zig", LangKind::Grammar),
            ("a.json", "json", LangKind::ProfileOnly),
            ("a.yaml", "yaml", LangKind::ProfileOnly),
            ("a.toml", "toml", LangKind::ProfileOnly),
            ("a.md", "markdown", LangKind::ProfileOnly),
            ("a.sql", "sql", LangKind::ProfileOnly),
            ("a.html", "html", LangKind::Grammar),
            ("a.css", "css", LangKind::Grammar),
            ("a.scss", "scss", LangKind::ProfileOnly),
            ("a.less", "less", LangKind::ProfileOnly),
            ("a.txt", "text", LangKind::ProfileOnly),
            ("a.jl", "julia", LangKind::ProfileOnly),
            ("a.tf", "hcl", LangKind::ProfileOnly),
            ("a.proto", "protobuf", LangKind::ProfileOnly),
            ("a.graphql", "graphql", LangKind::ProfileOnly),
        ];
        for (path, lang, kind) in cases {
            let d = detect(path);
            assert_eq!(d.lang, lang, "{path}");
            assert_eq!(d.kind, kind, "{path}");
        }
    }

    #[test]
    fn filename_detection() {
        assert_eq!(detect("Makefile").lang, "make");
        assert_eq!(detect("Dockerfile").lang, "dockerfile");
        assert_eq!(detect("CMakeLists.txt").lang, "cmake");
        assert_eq!(detect("Gemfile").lang, "ruby");
        assert_eq!(detect("src/Makefile").lang, "make");
    }

    #[test]
    fn unknown_extension_is_unknown() {
        let d = detect("file.zzz");
        assert_eq!(d.lang, "unknown");
        assert_eq!(d.kind, LangKind::Unknown);
        assert_eq!(d.tier, Tier::Generic);
    }

    #[test]
    fn shebang_detection() {
        assert_eq!(
            detect_with_content("script", "#!/usr/bin/env python3\nprint(1)\n").lang,
            "python"
        );
        assert_eq!(
            detect_with_content("run", "#!/bin/bash\necho hi\n").lang,
            "shell"
        );
        assert_eq!(
            detect_with_content("run", "#!/usr/bin/env node\nconsole.log(1)\n").lang,
            "javascript"
        );
        // Extension wins over shebang.
        assert_eq!(
            detect_with_content("x.py", "#!/bin/bash\necho hi\n").lang,
            "python"
        );
    }

    #[test]
    fn content_sniff_json_and_yaml() {
        assert_eq!(
            detect_with_content("data", "{\"a\": 1, \"b\": [1, 2]}\n").lang,
            "json"
        );
        assert_eq!(
            detect_with_content("data", "name: value\nother: 2\n").lang,
            "yaml"
        );
        assert_eq!(detect_with_content("data", "just some prose\n").lang, "unknown");
    }

    #[test]
    fn auto_tier_prefers_profile_over_generic() {
        // Grammar languages stay treesitter; profile-only languages
        // resolve to the profile tier; unknown stays generic.
        assert_eq!(detect("a.rs").tier, Tier::Treesitter);
        assert_eq!(detect("a.tsx").tier, Tier::Treesitter);
        assert_eq!(detect("a.css").tier, Tier::Treesitter);
        assert_eq!(detect("a.html").tier, Tier::Treesitter);
        // scss/less deliberately stay generic (see from_extension).
        assert_eq!(detect("a.scss").tier, Tier::Generic);
        assert_eq!(detect("a.less").tier, Tier::Generic);
        assert_eq!(from_name("tsx").lang, "tsx");
        assert_eq!(from_name("tsx").kind, LangKind::Grammar);
        assert_eq!(detect("a.pl").tier, Tier::Profile);
        assert_eq!(detect("a.jl").tier, Tier::Profile);
        assert_eq!(detect("a.tf").tier, Tier::Profile);
        // No markdown profile ships (the profile tier would drop
        // prose between headings); markdown stays generic.
        assert_eq!(detect("a.md").tier, Tier::Generic);
        assert_eq!(detect("a.zzz").tier, Tier::Generic);
        assert_eq!(from_name("terraform").lang, "hcl");
    }

    #[test]
    fn lang_override_known_and_unknown() {
        assert_eq!(from_name("Python").lang, "python");
        assert_eq!(from_name("Python").kind, LangKind::Grammar);
        assert_eq!(from_name("klingon").lang, "klingon");
        assert_eq!(from_name("klingon").kind, LangKind::Unknown);
    }
}

//! Step 0.5 highlighting: snapshot tests of the styled spans
//! the engine produces for fixture sources (the plan's
//! acceptance set — Rust, Go, Python — plus JavaScript, C
//! and Ruby), and a coverage test that every one of the 21
//! grammar languages compiles its query and produces
//! captures on a representative snippet.
//!
//! The snapshot format is one line per span:
//! `L<line> [<start>..<end>) <Group> <text>` with character
//! offsets over the source line. The expectations below were
//! verified against the reference highlighter's own output
//! (tree-sitter-highlight run on these fixtures), not merely
//! frozen: function names are Function where the reference
//! says so, constants win their predicate-gated ties against
//! the `(identifier) @variable` catch-all, attributes are
//! Property — and Go method names are Property too, because
//! the reference produces exactly that for the Go query
//! (its blanket patterns are emitted after its function
//! patterns). The two
//! known faithful-to-the-query quirks are visible — Rust
//! macro token trees highlight only partially (`self.name`
//! inside `format!(...)`: the field gets no span, as in any
//! consumer of this query), and a bare Ruby identifier in
//! expression position reads as a method call (the query's
//! `#is-not? local` gate is a property predicate the engine
//! does not evaluate).

use rrg_view::highlight::highlight;

/// Render a source's spans in the snapshot format.
fn dump(lang: &str, src: &str) -> String {
    let lines: Vec<String> = src.lines().map(str::to_string).collect();
    let h = highlight(lang, &lines).unwrap_or_else(|| panic!("no highlights for {lang}"));
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        for &(s, e, g) in h.line(i + 1) {
            let text: String = line.chars().skip(s).take(e - s).collect();
            out.push_str(&format!("L{} [{s}..{e}) {:?} {:?}\n", i + 1, g, text));
        }
    }
    out
}

fn assert_snapshot(lang: &str, src: &str, expected: &str) {
    assert_eq!(dump(lang, src), expected, "span snapshot diverged for {lang}");
}

#[test]
fn snapshot_rust() {
    assert_snapshot(
        "rust",
        "// Greeter module.\npub struct Greeter {\n    pub name: String,\n}\n\nimpl Greeter {\n    pub fn greet(&self) -> String {\n        format!(\"hello {}\", self.name)\n    }\n}\n",
        r##"L1 [0..18) Comment "// Greeter module."
L2 [0..3) Keyword "pub"
L2 [4..10) Keyword "struct"
L2 [11..18) Type "Greeter"
L2 [19..20) Operator "{"
L3 [4..7) Keyword "pub"
L3 [8..12) Property "name"
L3 [12..13) Operator ":"
L3 [14..20) Type "String"
L3 [20..21) Operator ","
L4 [0..1) Operator "}"
L6 [0..4) Keyword "impl"
L6 [5..12) Type "Greeter"
L6 [13..14) Operator "{"
L7 [4..7) Keyword "pub"
L7 [8..10) Keyword "fn"
L7 [11..16) Function "greet"
L7 [16..18) Operator "(&"
L7 [18..22) Variable "self"
L7 [22..23) Operator ")"
L7 [27..33) Type "String"
L7 [34..35) Operator "{"
L8 [8..15) Function "format!"
L8 [15..16) Operator "("
L8 [16..26) String "\"hello {}\""
L8 [26..27) Operator ","
L8 [28..32) Variable "self"
L8 [32..33) Operator "."
L8 [37..38) Operator ")"
L9 [4..5) Operator "}"
L10 [0..1) Operator "}"
"##,
    );
}

#[test]
fn snapshot_go() {
    assert_snapshot(
        "go",
        "package main\n\nimport \"fmt\"\n\ntype Server struct {\n\tAddr string\n}\n\nfunc (s *Server) Start() error {\n\tfmt.Println(\"listening on\", s.Addr)\n\treturn nil\n}\n",
        r##"L1 [0..7) Keyword "package"
L3 [0..6) Keyword "import"
L3 [7..12) String "\"fmt\""
L5 [0..4) Keyword "type"
L5 [5..11) Type "Server"
L5 [12..18) Keyword "struct"
L6 [1..5) Property "Addr"
L6 [6..12) Type "string"
L9 [0..4) Keyword "func"
L9 [6..7) Variable "s"
L9 [8..9) Operator "*"
L9 [9..15) Type "Server"
L9 [17..22) Property "Start"
L9 [25..30) Type "error"
L10 [1..4) Variable "fmt"
L10 [5..12) Property "Println"
L10 [13..27) String "\"listening on\""
L10 [29..30) Variable "s"
L10 [31..35) Property "Addr"
L11 [1..7) Keyword "return"
L11 [8..11) Constant "nil"
"##,
    );
}

#[test]
fn snapshot_python() {
    assert_snapshot(
        "python",
        "class Greeter:\n    def __init__(self, name):\n        self.name = name\n\n    def greet(self):\n        return f\"hello {self.name}\"\n",
        r##"L1 [0..5) Keyword "class"
L1 [6..13) Type "Greeter"
L2 [4..7) Keyword "def"
L2 [8..16) Function "__init__"
L2 [17..21) Variable "self"
L2 [23..27) Variable "name"
L3 [8..12) Variable "self"
L3 [13..17) Property "name"
L3 [18..19) Operator "="
L3 [20..24) Variable "name"
L5 [4..7) Keyword "def"
L5 [8..13) Function "greet"
L5 [14..18) Variable "self"
L6 [8..14) Keyword "return"
L6 [15..23) String "f\"hello "
L6 [23..24) Operator "{"
L6 [24..28) Variable "self"
L6 [28..29) String "."
L6 [29..33) Property "name"
L6 [33..34) Operator "}"
L6 [34..35) String "\""
"##,
    );
}

#[test]
fn snapshot_javascript() {
    assert_snapshot(
        "javascript",
        "const MAX = 10;\n\nfunction greet(name) {\n  return `hello ${name.toUpperCase()}`;\n}\n",
        r##"L1 [0..5) Keyword "const"
L1 [6..9) Constant "MAX"
L1 [10..11) Operator "="
L1 [12..14) Constant "10"
L1 [14..15) Operator ";"
L3 [0..8) Keyword "function"
L3 [9..14) Function "greet"
L3 [14..15) Operator "("
L3 [15..19) Variable "name"
L3 [19..20) Operator ")"
L3 [21..22) Operator "{"
L4 [2..8) Keyword "return"
L4 [9..16) String "`hello "
L4 [16..18) Operator "${"
L4 [18..22) Variable "name"
L4 [22..23) Operator "."
L4 [23..34) Function "toUpperCase"
L4 [34..37) Operator "()}"
L4 [37..38) String "`"
L4 [38..39) Operator ";"
L5 [0..1) Operator "}"
"##,
    );
}

#[test]
fn snapshot_c() {
    assert_snapshot(
        "c",
        "#include <stdio.h>\n\n#define MAX 10\n\nint add(int a, int b) {\n    return a + b;\n}\n\nint main(void) {\n    printf(\"sum %d\\n\", add(1, 2));\n    return 0;\n}\n",
        r##"L1 [0..8) Keyword "#include"
L1 [9..18) String "<stdio.h>"
L3 [0..7) Keyword "#define"
L3 [8..11) Constant "MAX"
L5 [0..3) Type "int"
L5 [4..7) Function "add"
L5 [8..11) Type "int"
L5 [12..13) Variable "a"
L5 [15..18) Type "int"
L5 [19..20) Variable "b"
L6 [4..10) Keyword "return"
L6 [11..12) Variable "a"
L6 [13..14) Operator "+"
L6 [15..16) Variable "b"
L6 [16..17) Operator ";"
L9 [0..3) Type "int"
L9 [4..8) Function "main"
L9 [9..13) Type "void"
L10 [4..10) Function "printf"
L10 [11..21) String "\"sum %d\\n\""
L10 [23..26) Function "add"
L10 [27..28) Constant "1"
L10 [30..31) Constant "2"
L10 [33..34) Operator ";"
L11 [4..10) Keyword "return"
L11 [11..12) Constant "0"
L11 [12..13) Operator ";"
"##,
    );
}

#[test]
fn snapshot_ruby() {
    assert_snapshot(
        "ruby",
        "class Greeter\n  def initialize(name)\n    @name = name\n  end\n\n  def greet\n    \"hello #{@name}\"\n  end\nend\n",
        r##"L1 [0..5) Keyword "class"
L1 [6..13) Type "Greeter"
L2 [2..5) Keyword "def"
L2 [6..16) Function "initialize"
L2 [16..17) Operator "("
L2 [17..21) Variable "name"
L2 [21..22) Operator ")"
L3 [4..9) Property "@name"
L3 [10..11) Operator "="
L3 [12..16) Function "name"
L4 [2..5) Keyword "end"
L6 [2..5) Keyword "def"
L6 [6..11) Function "greet"
L7 [4..11) String "\"hello "
L7 [11..13) Operator "#{"
L7 [13..18) Property "@name"
L7 [18..19) Operator "}"
L7 [19..20) String "\""
L8 [2..5) Keyword "end"
L9 [0..3) Keyword "end"
"##,
    );
}

/// Every grammar language: the query compiles against the
/// pinned core and produces at least one capture on a
/// representative snippet. A language whose query fails
/// falls back to plain rendering in the viewer — this test
/// is what keeps that from happening silently.
#[test]
fn all_grammar_languages_produce_captures() {
    let cases: &[(&str, &str)] = &[
        ("rust", "fn main() { let s = \"hi\"; println!(\"{}\", s); }\n"),
        ("python", "def f(x):\n    return x + 1  # comment\n"),
        ("javascript", "function f(x) { return x + 1; }\n"),
        ("typescript", "function f(x: number): number { return x; } // c\n"),
        ("go", "package main\n\nfunc main() { println(\"hi\") }\n"),
        ("c", "int main(void) { return 0; } // done\n"),
        ("cpp", "int main() { return 0; } // done\n"),
        ("java", "class A { int x = 1; String s = \"hi\"; }\n"),
        ("csharp", "class A { static void Main() { var s = \"hi\"; } }\n"),
        ("ruby", "def f(x)\n  x + 1\nend\n"),
        ("php", "<?php function f($x) { return $x; } // c\n"),
        ("swift", "func f(_ x: Int) -> Int { return x } // c\n"),
        ("scala", "object A { def f(x: Int): Int = x } // c\n"),
        ("haskell", "f :: Int -> Int\nf x = x + 1 -- c\n"),
        ("lua", "local function f(x) return x end -- c\n"),
        ("r", "f <- function(x) { x + 1 } # c\n"),
        ("shell", "#!/bin/bash\necho \"hi\" # c\n"),
        ("zig", "const std = @import(\"std\");\npub fn main() void {} // c\n"),
        ("dart", "void main() { print('hi'); } // c\n"),
        ("elixir", "defmodule M do\n  def f(x), do: x\nend\n"),
        ("erlang", "-module(m).\n-export([f/1]).\nf(X) -> X.\n"),
    ];
    assert_eq!(cases.len(), 21);
    for (lang, src) in cases {
        let lines: Vec<String> = src.lines().map(str::to_string).collect();
        let h = highlight(lang, &lines)
            .unwrap_or_else(|| panic!("{lang}: query failed to compile or parse failed"));
        let n: usize = h.lines.iter().map(Vec::len).sum();
        assert!(n > 0, "{lang}: query compiled but produced no captures");
    }
}

/// With the TUI's own outline options (comments on), an
/// unattached comment block becomes a `comment` section, and
/// its header row colours: the comment title ties verbatim to
/// its declaration line (the comment line itself), so the
/// header-span correspondence rule applies and the whole
/// title carries the highlight parse's `Group::Comment` span.
#[test]
fn comment_section_title_is_coloured_comment() {
    use std::collections::HashSet;

    use rrg_view::highlight::Group;
    use rrg_view::model::{build_tree, visible_rows_hl, RowKind};
    use rrg_view::outline::outline_loaded;

    let src = "fn a() {\n}\n\n// Floating comment line one.\n// Floating comment line two.\n\nfn b() {\n}\n";
    let profiles = rrg::tier2::LazyProfiles::new(None);
    let (outline, lines) = outline_loaded("probe.rs", src.as_bytes(), src, &profiles);
    // The TUI options produced a `comment` section for the
    // unattached block.
    assert!(
        outline.sections.iter().any(|s| s.kind == "comment"),
        "expected a comment section, got {:?}",
        outline
            .sections
            .iter()
            .map(|s| s.kind.as_str())
            .collect::<Vec<_>>()
    );
    // Highlights computed the way app.rs's Model does: once,
    // from the outline's language over the file's lines.
    let hl = highlight(&outline.lang, &lines).expect("rust highlights");
    let nodes = build_tree(&outline.sections);
    let rows = visible_rows_hl(
        "probe.rs",
        &outline.sections,
        &nodes,
        &lines,
        &HashSet::new(),
        Some(&hl),
    );
    let row = rows
        .iter()
        .find(|r| matches!(r.kind, RowKind::Section { .. }) && r.text.contains("Floating"))
        .expect("comment section header row exists");
    // 8 source lines → line-number column width 1, so the
    // description area starts at char 6 ("4 | ▶ ": the
    // gutter plus the fold-marker field — the comment
    // section spans two lines, so it is foldable).
    assert_eq!(row.text, "4 | ▶ // Floating comment line one.");
    assert!(!row.spans.is_empty(), "comment title is coloured");
    assert!(
        row.spans.iter().all(|&(_, _, g)| g == Group::Comment),
        "all spans are Group::Comment: {:?}",
        row.spans
    );
    // Every span lies inside the description area, and together
    // they cover the whole title text.
    let desc_start = 6;
    let text_len = row.text.chars().count();
    assert!(row
        .spans
        .iter()
        .all(|&(s, e, _)| s >= desc_start && e <= text_len));
    assert_eq!(row.spans, vec![(desc_start, text_len, Group::Comment)]);
}

/// Profile-tier and unknown languages have no grammar:
/// highlighting declines and the viewer renders plain.
#[test]
fn no_grammar_no_highlights() {
    for lang in ["powershell", "julia", "hcl", "markdown", "totally-unknown"] {
        let lines: Vec<String> = vec!["some text".to_string()];
        assert!(highlight(lang, &lines).is_none(), "{lang} must fall back");
    }
}

//! CLI parity: the viewer's collapsed rows must be byte-identical
//! to the library renderer's output (`rrg <file>` at the CLI's
//! default depth of 1) for the same outline. These tests produce
//! outlines through the same pipeline the viewer uses and compare
//! against `rrg::output::render_outline_text` directly; the
//! end-to-end diff against the real `rrg` binary is a separate
//! check (it also covers the tier-dispatch mirror).

use std::collections::HashSet;

use rrg::output::{render_outline_text, RenderOpts};
use rrg_view::model::{build_tree, visible_rows};
use rrg_view::outline::outline_loaded;

fn collapsed_text(path: &str, source: &str) -> (String, String) {
    let profiles = rrg::tier2::LazyProfiles::new(None);
    let (outline, lines) = outline_loaded(path, source.as_bytes(), source, &profiles);
    let cli = render_outline_text(
        &outline,
        &RenderOpts {
            depth: 1,
            sig_len: 100,
            comment_len: 80,
            max_tokens: None,
            show_comments: false,
        },
    )
    .text;
    let nodes = build_tree(&outline.sections);
    let rows = visible_rows(path, &outline.sections, &nodes, &lines, &HashSet::new());
    let mut viewer = String::new();
    for r in &rows {
        viewer.push_str(&r.text);
        viewer.push('\n');
    }
    (cli, viewer)
}

fn assert_parity(path: &str, source: &str) {
    let (cli, viewer) = collapsed_text(path, source);
    assert_eq!(viewer, cli, "collapsed rows diverge for {path}");
}

#[test]
fn parity_rust() {
    assert_parity(
        "sample.rs",
        "//! Module docs.\n\npub struct Point {\n    pub x: f64,\n    pub y: f64,\n}\n\nimpl Point {\n    pub fn new(x: f64, y: f64) -> Self {\n        Self { x, y }\n    }\n\n    pub fn norm(&self) -> f64 {\n        (self.x * self.x + self.y * self.y).sqrt()\n    }\n}\n\nfn main() {\n    let p = Point::new(3.0, 4.0);\n    println!(\"{}\", p.norm());\n}\n",
    );
}

#[test]
fn parity_go() {
    assert_parity(
        "sample.go",
        "package main\n\nimport \"fmt\"\n\ntype Server struct {\n\tAddr string\n}\n\nfunc (s *Server) Start() error {\n\tfmt.Println(\"listening on\", s.Addr)\n\treturn nil\n}\n\nfunc main() {\n\ts := &Server{Addr: \":8080\"}\n\tif err := s.Start(); err != nil {\n\t\tpanic(err)\n\t}\n}\n",
    );
}

#[test]
fn parity_python() {
    assert_parity(
        "sample.py",
        "class Greeter:\n    def __init__(self, name):\n        self.name = name\n\n    def greet(self):\n        return f\"hello {self.name}\"\n\n\ndef main():\n    g = Greeter(\"world\")\n    print(g.greet())\n",
    );
}

#[test]
fn parity_powershell_profile() {
    assert_parity(
        "sample.ps1",
        "function Get-Thing {\n    param(\n        [string]$Name,\n        [switch]$Force\n    )\n    if ($Force) {\n        Write-Output \"forced $Name\"\n    } else {\n        Write-Output $Name\n    }\n}\n\nfunction Set-Thing {\n    param([string]$Name)\n    Write-Output \"set $Name\"\n}\n",
    );
}

#[test]
fn parity_markdown_generic() {
    assert_parity(
        "sample.txt",
        "just some prose\nspread over\nseveral lines\n\nanother paragraph here\nwith two lines\n",
    );
}

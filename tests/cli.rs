//! CLI integration tests for `rrg` (P1).
//!
//! Spawns the built binary (`CARGO_BIN_EXE_rrg`) — no extra test
//! dependencies. Each test uses its own temp directory so tests can
//! run in parallel. As the suite runs as root, permission-based
//! unreadable-file tests would not fail to read; the unreadable case
//! is covered with a dangling symlink instead.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn rrg_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rrg"))
}

fn run(args: &[&str]) -> Output {
    Command::new(rrg_bin())
        .args(args)
        .output()
        .expect("rrg binary must run")
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(rrg_bin())
        .args(args)
        .current_dir(dir)
        .output()
        .expect("rrg binary must run")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// A fresh temp dir per test, removed on drop.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir()
            .join(format!("rrg-it-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempDir { path }
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.path.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, content).unwrap();
        p
    }

    fn write_bytes(&self, rel: &str, content: &[u8]) -> PathBuf {
        let p = self.path.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, content).unwrap();
        p
    }

    fn arg(&self, rel: &str) -> String {
        self.path.join(rel).to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

const PY: &str = "import os\n\ndef foo():\n    x = 1\n    return x\n\ndef bar():\n    pass\n";

#[test]
fn outline_single_file_exit_0_and_header() {
    let d = TempDir::new("single");
    let f = d.write("a.py", PY);
    let o = run(&[f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(out.lines().next().unwrap().ends_with("a.py"), "{out}");
    assert!(out.contains(" | "), "{out}");
    assert!(stderr(&o).is_empty(), "stderr: {}", stderr(&o));
}

#[test]
fn depth_zero_is_header_only() {
    let d = TempDir::new("depth0");
    let f = d.write("a.py", PY);
    let o = run(&[f.to_str().unwrap(), "-d", "0"]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(out.lines().next().unwrap().ends_with("a.py"), "{out}");
    assert!(!out.contains(" | "), "{out}");
}

#[test]
fn depth_positional_shorthand() {
    let d = TempDir::new("depthpos");
    // Tier 1: the method is a depth-2 section of the class.
    let f = d.write("a.py", "class Greeter:\n    def greet(self):\n        return 'hi'\n");
    let o = run(&[f.to_str().unwrap(), "2"]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    // Depth 2 shows the method (indented child line).
    assert!(out.contains("L2-3 |   def greet(self):"), "{out}");
}

#[test]
fn file_literally_named_3_is_a_path_not_depth() {
    let d = TempDir::new("named3");
    d.write("3", "hello\nworld\n");
    // `rrg 3` inside the dir: "3" exists as a file, so it stays a path.
    let o = run_in(&d.path, &["3"]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    assert_eq!(out.lines().next().unwrap(), "3", "{out}");
    assert!(out.contains("L1-2 | hello"), "{out}");
    // And `rrg 3 2` outlines file "3" at depth 2.
    let o2 = run_in(&d.path, &["3", "2"]);
    assert_eq!(o2.status.code(), Some(0), "stderr: {}", stderr(&o2));
}

#[test]
fn multiple_files_and_directory_walk_sorted() {
    let d = TempDir::new("multi");
    d.write("b.py", "b = 1\n");
    d.write("a.py", "a = 1\n");
    d.write("sub/c.py", "c = 1\n");
    let o = run(&[&d.arg("b.py"), &d.arg("a.py")]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    // Input order is kept for explicit files.
    assert!(out.find("b.py").unwrap() < out.find("a.py").unwrap(), "{out}");
    // Directory walk is sorted.
    let o2 = run(&[d.path.to_str().unwrap()]);
    assert_eq!(o2.status.code(), Some(0));
    let out2 = stdout(&o2);
    let pa = out2.find("a.py").unwrap();
    let pb = out2.find("b.py").unwrap();
    let pc = out2.find("c.py").unwrap();
    assert!(pa < pb && pb < pc, "{out2}");
}

#[test]
fn directory_walk_respects_gitignore() {
    let d = TempDir::new("gitignore");
    d.write(".gitignore", "ignored.py\n");
    d.write("kept.py", "x = 1\n");
    d.write("ignored.py", "y = 1\n");
    let o = run(&[d.path.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(out.contains("kept.py"), "{out}");
    assert!(!out.contains("ignored.py"), "{out}");
}

#[test]
fn nonexistent_path_errors_but_others_succeed_exit_1() {
    let d = TempDir::new("missing");
    let f = d.write("a.py", PY);
    let o = run(&[f.to_str().unwrap(), "no-such-file.rs"]);
    assert_eq!(o.status.code(), Some(1));
    let err = stderr(&o);
    assert!(err.contains("ERROR no-such-file.rs not found"), "{err}");
    // The good file is still outlined on stdout.
    assert!(stdout(&o).contains("a.py\n"), "{}", stdout(&o));
}

#[test]
fn dangling_symlink_is_an_error_exit_1() {
    let d = TempDir::new("dangling");
    let link = d.path.join("broken.py");
    #[cfg(unix)]
    std::os::unix::fs::symlink("does-not-exist.py", &link).unwrap();
    let o = run(&[link.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("ERROR"), "{}", stderr(&o));
}

#[test]
fn binary_file_skipped_with_notice_exit_0() {
    let d = TempDir::new("binary");
    let f = d.write_bytes("a.bin", b"hello\x00world\nmore\n");
    let o = run(&[f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(stderr(&o).contains("NOTICE"), "{}", stderr(&o));
    assert!(stderr(&o).contains("binary"), "{}", stderr(&o));
    assert!(!stdout(&o).contains("a.bin"), "{}", stdout(&o));
}

#[test]
fn oversized_file_skipped_with_notice() {
    let d = TempDir::new("oversized");
    let f = d.write("a.py", "x = 1\n");
    let o = run(&["--max-file-bytes", "3", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(stderr(&o).contains("NOTICE"), "{}", stderr(&o));
    assert!(stderr(&o).contains("over --max-file-bytes"), "{}", stderr(&o));
}

#[test]
fn no_args_is_usage_error_exit_2() {
    let o = run(&[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("usage"), "{}", stderr(&o));
}

#[test]
fn json_output_is_valid_and_carries_tier() {
    let d = TempDir::new("json");
    let f = d.write("a.py", PY);
    let o = run(&["--json", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    let v: serde_json::Value = serde_json::from_str(out.trim()).expect("valid JSON");
    assert_eq!(v["tier"], "treesitter");
    assert_eq!(v["lang"], "python");
    assert!(v["sections"][0].get("id").is_none());
    // Kind is in JSON (Round A: restored); the first section is the
    // `import os` imports group, kind `imports`.
    assert_eq!(v["sections"][0]["kind"], "imports");
    assert_eq!(v["sections"][0]["description"], "import os");
    assert!(v["hash"].as_str().unwrap().len() == 6);
    assert!(v["stats"]["total_sections"].as_u64().unwrap() >= 3);
}

#[test]
fn json_carries_fallback_and_unknown_language() {
    // Check 3: degraded parsing is visible programmatically.
    // A normal file carries no fallback/lang_unknown/degraded keys.
    let d = TempDir::new("degraded");
    let f = d.write("a.py", PY);
    let o = run(&["--json", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_str(stdout(&o).trim()).expect("valid JSON");
    assert!(v.get("fallback_reason").is_none());
    assert!(v.get("lang_unknown").is_none());
    assert!(v.get("degraded").is_none());
    // An explicitly requested unknown language is flagged, and
    // noted on stderr — but still outlines (exit 0).
    let o = run(&["--json", "--lang", "klingon", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_str(stdout(&o).trim()).expect("valid JSON");
    assert_eq!(v["lang_unknown"], true);
    assert_eq!(v["lang"], "klingon");
    assert!(stderr(&o).contains("language 'klingon' is not recognized"));
    // An explicit --tier request that cannot be satisfied is a
    // fallback with a machine-readable reason and degraded=true.
    let y = d.write("b.yml", "name: x\njobs:\n  build:\n    steps:\n      - run: echo hi\n");
    let o = run(&["--json", "--tier", "treesitter", y.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_str(stdout(&o).trim()).expect("valid JSON");
    assert_eq!(v["tier"], "generic");
    assert_eq!(v["fallback_reason"], "no-grammar");
    assert_eq!(v["degraded"], true);
}

#[test]
fn hash_is_deterministic_across_runs() {
    let d = TempDir::new("hashdet");
    let f = d.write("a.py", PY);
    let o1 = run(&[f.to_str().unwrap()]);
    let o2 = run(&[f.to_str().unwrap()]);
    let header = |o: &Output| stdout(o).lines().next().unwrap().to_string();
    assert_eq!(header(&o1), header(&o2));
}

#[test]
fn max_tokens_reduces_depth_and_notes_it() {
    let d = TempDir::new("maxtok");
    let f = d.write("a.py", PY);
    let o = run(&["-d", "3", "--max-tokens", "10", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(out.contains("# depth reduced 3 ->"), "{out}");
    assert!(out.contains("to fit 10 tokens"), "{out}");
}

#[test]
fn stats_go_to_stderr_with_total() {
    let d = TempDir::new("stats");
    let f = d.write("a.py", PY);
    let o = run(&["--stats", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let err = stderr(&o);
    assert!(err.contains("stats "), "{err}");
    assert!(err.contains("stats total:"), "{err}");
    assert!(err.contains("tier=treesitter"), "{err}");
    // The run total agrees with the single file's tier.
    let total = err.lines().find(|l| l.starts_with("stats total:")).unwrap();
    assert!(total.contains("tier=treesitter"), "{total}");
    assert!(stdout(&o).contains(" | "), "{}", stdout(&o));
    // A run mixing tiers reports the total as mixed.
    let g = d.write("b.md", "# Title\n\nText.\n");
    let o2 = run(&["--stats", f.to_str().unwrap(), g.to_str().unwrap()]);
    assert_eq!(o2.status.code(), Some(0));
    let err2 = stderr(&o2);
    let total2 = err2.lines().find(|l| l.starts_with("stats total:")).unwrap();
    assert!(total2.contains("tier=mixed"), "{total2}");
}

#[test]
fn tier_flag_treesitter_works_and_profile_notices() {
    let d = TempDir::new("tierflag");
    let f = d.write("a.py", PY);
    // P2: the tree-sitter tier is implemented — no notice, tier is
    // treesitter. The tier is observed via `--json` (the text header
    // no longer shows it).
    let o = run(&["--tier", "treesitter", "--json", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(!stderr(&o).contains("not yet implemented"), "{}", stderr(&o));
    assert!(stdout(&o).contains("\"tier\":\"treesitter\""), "{}", stdout(&o));
    // P3: the profile tier is implemented — no notice, tier is
    // profile.
    let o = run(&["--tier", "profile", "--json", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(!stderr(&o).contains("not yet implemented"), "{}", stderr(&o));
    assert!(stdout(&o).contains("\"tier\":\"profile\""), "{}", stdout(&o));
    // `--tier profile` on a language with no profile notes it once
    // and falls back to generic.
    let g2 = d.write("c.json", "{\"a\": 1}\n");
    let o = run(&["--tier", "profile", "--json", g2.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(stderr(&o).contains("has no profile for 'json'"), "{}", stderr(&o));
    assert!(stdout(&o).contains("\"tier\":\"generic\""), "{}", stdout(&o));
    // `--tier generic` is explicit and silent.
    let o = run(&["--tier", "generic", "--json", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(!stderr(&o).contains("not yet implemented"), "{}", stderr(&o));
    assert!(stdout(&o).contains("\"tier\":\"generic\""), "{}", stdout(&o));
    // `--tier treesitter` on a language with no grammar notes it
    // once and falls back to generic.
    let g = d.write("b.txt", "x = 1\n");
    let o = run(&["--tier", "treesitter", "--json", g.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(stderr(&o).contains("has no grammar for 'text'"), "{}", stderr(&o));
    assert!(stdout(&o).contains("\"tier\":\"generic\""), "{}", stdout(&o));
}

#[test]
fn lang_override_changes_label() {
    let d = TempDir::new("lang");
    let f = d.write("a.txt", "x = 1\n");
    let o = run(&["--lang", "python", "--json", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_str(stdout(&o).trim()).expect("valid JSON");
    assert_eq!(v["lang"], "python");
}

#[test]
fn minified_file_is_one_opaque_section() {
    let d = TempDir::new("minified");
    let long = "x".repeat(20_000);
    let f = d.write("a.js", &long);
    let o = run(&[f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    // One opaque section, truncated (the ellipsis), not the whole 50 MB line.
    assert!(out.contains("…"), "{out}");
    assert_eq!(out.matches(" | ").count(), 1, "{out}");
}

#[test]
fn crlf_bom_and_invalid_utf8_outline() {
    let d = TempDir::new("crlf");
    let f = d.write_bytes("a.txt", b"\xef\xbb\xbfline one\r\nline two\r\nline three\r\n");
    let o = run(&[f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(stdout(&o).contains("line one"), "{}", stdout(&o));
    // Invalid UTF-8 is decoded lossily, not an error.
    let g = d.write_bytes("b.txt", b"good line\nbad \xff\xfe bytes\nlast\n");
    let o2 = run(&[g.to_str().unwrap()]);
    assert_eq!(o2.status.code(), Some(0));
    assert!(stdout(&o2).contains("good line"), "{}", stdout(&o2));
}

#[test]
fn broken_pipe_exits_quietly_not_panic() {
    use std::io::{BufRead, BufReader};
    let d = TempDir::new("pipe");
    let mut big = String::new();
    for i in 0..2000 {
        big.push_str(&format!("fn f{i}() {{}}\n\n"));
    }
    let f = d.write("a.rs", &big);
    let mut child = Command::new(rrg_bin())
        .args([f.to_str().unwrap(), "2"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Read one line, then close the pipe: the child must exit
    // quietly (0), not panic on EPIPE (101). The first line is the
    // header (just the path now; 2,000 single-line fns = 4,000 lines).
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.trim_end().ends_with("a.rs"), "{line}");
    drop(reader);
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0), "exit was {status:?}");
}

#[test]
fn outline_fixtures_do_not_error() {
    // Every shipped fixture outlines with exit 0 and a header.
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for rel in [
        "fixtures/rust/sample.rs",
        "fixtures/python/sample.py",
        "fixtures/javascript/sample.js",
        "fixtures/typescript/sample.ts",
        "fixtures/go/sample.go",
        "fixtures/c/sample.c",
        "fixtures/cpp/sample.cpp",
        "fixtures/java/sample.java",
        "fixtures/csharp/sample.cs",
        "fixtures/ruby/sample.rb",
        "fixtures/php/sample.php",
        "fixtures/swift/sample.swift",
        "fixtures/scala/sample.scala",
        "fixtures/haskell/sample.hs",
        "fixtures/lua/sample.lua",
        "fixtures/r/sample.R",
        "fixtures/shell/sample.sh",
        "fixtures/zig/sample.zig",
        "fixtures/dart/sample.dart",
        "fixtures/elixir/sample.ex",
        "fixtures/erlang/sample.erl",
        "fixtures/markdown/sample.md",
        "fixtures/yaml/sample.yaml",
        "fixtures/toml/sample.toml",
        "fixtures/json/sample.json",
        "fixtures/text/sample.txt",
        "fixtures/makefile/Makefile",
    ] {
        let p = manifest.join(rel);
        let o = run(&[p.to_str().unwrap(), "2"]);
        assert_eq!(o.status.code(), Some(0), "{rel}: {}", stderr(&o));
        assert!(stdout(&o).contains(" | "), "{rel}: {}", stdout(&o));
    }
}

#[test]
fn profile_dir_loads_custom_profile_and_skips_malformed() {
    let d = TempDir::new("profiledir");
    let pdir = d.path.join("profiles");
    fs::create_dir_all(&pdir).unwrap();
    fs::write(
        pdir.join("klingon.toml"),
        "id = \"klingon\"\nextensions = [\"klingon\"]\nblock_style = \"braces\"\n[[declaration]]\nkind = \"fn\"\npattern = \"^Qapla' (?P<name>[A-Za-z]+)\"\nname_group = \"name\"\n",
    )
    .unwrap();
    fs::write(pdir.join("broken.toml"), "id = \n").unwrap();
    let f = d.write("a.klingon", "Qapla' greet {\n    print 1;\n}\n");
    let o = Command::new(rrg_bin())
        .args(["--tier", "profile", "--profile-dir", pdir.to_str().unwrap(), "--json", f.to_str().unwrap()])
        .output()
        .expect("rrg binary must run");
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    // Malformed profile is reported on stderr and skipped, no panic.
    assert!(stderr(&o).contains("skipping malformed profile"), "{}", stderr(&o));
    assert!(stderr(&o).contains("broken.toml"), "{}", stderr(&o));
    assert!(stdout(&o).contains("\"tier\":\"profile\""), "{}", stdout(&o));
    assert!(stdout(&o).contains("Qapla' greet {"), "{}", stdout(&o));
}

#[test]
fn user_profile_dir_loads_profiles() {
    // A fake HOME with .config/rrg/profiles/klingon.toml; the child
    // process inherits only this HOME, so the real home is untouched.
    let d = TempDir::new("userprofiles");
    let home = d.path.join("home");
    let pdir = home.join(".config").join("rrg").join("profiles");
    fs::create_dir_all(&pdir).unwrap();
    fs::write(
        pdir.join("klingon.toml"),
        "id = \"klingon\"\nextensions = [\"klingon\"]\nblock_style = \"braces\"\n[[declaration]]\nkind = \"fn\"\npattern = \"^Qapla' (?P<name>[A-Za-z]+)\"\nname_group = \"name\"\n",
    )
    .unwrap();
    let f = d.write("a.klingon", "Qapla' greet {\n    print 1;\n}\n");
    let o = Command::new(rrg_bin())
        .env("HOME", &home)
        .args(["--tier", "profile", "--json", f.to_str().unwrap()])
        .output()
        .expect("rrg binary must run");
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains("\"tier\":\"profile\""), "{}", stdout(&o));
}

#[test]
fn auto_tier_uses_profile_for_perl_and_treesitter_for_rust() {
    let d = TempDir::new("autotier");
    let pl = d.write("a.pl", "sub greet {\n    print 1;\n}\n");
    let o = run(&["--json", pl.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains("\"tier\":\"profile\""), "{}", stdout(&o));
    assert!(stdout(&o).contains("sub greet {"), "{}", stdout(&o));
    let rs = d.write("a.rs", "fn a() {\n    x();\n}\n");
    let o = run(&["--json", rs.to_str().unwrap()]);
    assert!(stdout(&o).contains("\"tier\":\"treesitter\""), "{}", stdout(&o));
    // A Rust file of only single-line fns yields zero tier-1
    // sections, so the tier-1 fallback routes to the profile tier.
    let sl = d.write("b.rs", "fn f0() {}\nfn f1() {}\n");
    let o = run(&["--json", sl.to_str().unwrap()]);
    assert!(stdout(&o).contains("\"tier\":\"profile\""), "{}", stdout(&o));
}

// ---------------------------------------------------------------------
// P4 robustness: empty / degenerate inputs, symlink loops, scale.
// ---------------------------------------------------------------------

#[test]
fn empty_file_outlines_to_header_only_exit_0() {
    let d = TempDir::new("empty");
    let f = d.write("a.txt", "");
    let o = run(&[f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.lines().next().unwrap().ends_with("a.txt"), "{out}");
    assert!(!out.contains(" | "), "{out}");
    // The tier fallback (generic, no grammar for text) is observed
    // via JSON.
    let o2 = run(&["--json", f.to_str().unwrap()]);
    assert!(stdout(&o2).contains("\"tier\":\"generic\""), "{}", stdout(&o2));
}

#[test]
fn comments_only_file_has_at_least_one_section() {
    let d = TempDir::new("commentsonly");
    let f = d.write("a.py", "# one\n# two\n# three\n");
    let o = run(&[f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains(" | "), "{}", stdout(&o));
}

#[test]
fn symlink_loop_directory_does_not_hang() {
    let d = TempDir::new("symlinkloop");
    d.write("a.py", "x = 1\n");
    // A symlink inside the walked dir pointing back at the dir
    // itself: the walker must not follow it into a loop.
    #[cfg(unix)]
    std::os::unix::fs::symlink(&d.path, d.path.join("loop")).unwrap();
    let o = run(&[d.path.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains("a.py"), "{}", stdout(&o));
}

#[test]
fn huge_directory_outlines() {
    // 300 small files in one directory: walked, outlined, exit 0.
    let d = TempDir::new("hugedir");
    for i in 0..300 {
        d.write(&format!("f{i:03}.py"), "x = 1\n");
    }
    let o = run(&[d.path.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(stdout(&o).lines().filter(|l| l.ends_with(".py")).count(), 300, "{}", stdout(&o).lines().count());
}

#[test]
fn deep_indent_file_outlines_end_to_end() {
    // 1,990-level indentation through the generic tier (a `.txt`
    // file has no grammar/profile), rendered at full depth: this
    // exercises the iterative tier-3 builder AND the iterative
    // renderer — the old recursive code overflowed here. 1,990 is
    // the deepest chain that fits the 2,000-char line rule (the
    // longest line is 1,989 spaces + "level1989" = 1,998 chars);
    // at 2,000 levels the paragraph minifies instead.
    let d = TempDir::new("deepindent");
    let mut src = String::new();
    for i in 0..1990 {
        src.push_str(&" ".repeat(i));
        src.push_str(&format!("level{i}\n"));
    }
    let f = d.write("deep.txt", &src);
    let o = run(&["--max-file-bytes", "10000000", "-d", "1990", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("level1989"), "{out}");
}

#[test]
fn fifty_mb_single_line_is_minified_via_cli() {
    let d = TempDir::new("bigline");
    let long = "x".repeat(50_000_000);
    let f = d.write("a.txt", &long);
    let o = run(&["--max-file-bytes", "60000000", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    // One opaque section, truncated (the ellipsis), not the whole 50 MB line.
    assert!(out.contains("…"), "{out}");
    assert_eq!(out.matches(" | ").count(), 1, "{out}");
}

#[test]
fn failing_file_does_not_abort_the_run() {
    let d = TempDir::new("mixedfail");
    let good = d.write("good.py", PY);
    let link = d.path.join("broken.py");
    #[cfg(unix)]
    std::os::unix::fs::symlink("does-not-exist.py", &link).unwrap();
    let o = run(&[good.to_str().unwrap(), link.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    assert!(stderr(&o).contains("ERROR"), "{}", stderr(&o));
    assert!(stdout(&o).contains("good.py\n"), "{}", stdout(&o));
}

#[test]
fn tree_mode_draws_branches() {
    let d = TempDir::new("tree");
    let f = d.write("a.py", PY);
    let o = run(&["--tree", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    // Tree-drawing characters and the file title line are present.
    assert!(out.contains("├──") || out.contains("└──"), "{out}");
    assert!(out.lines().next().unwrap().starts_with("a.py"), "{out}");
}

#[test]
fn tree_mode_json_wins_over_tree() {
    let d = TempDir::new("treejson");
    let f = d.write("a.py", PY);
    let o = run(&["--tree", "--json", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    let v: serde_json::Value = serde_json::from_str(out.trim()).expect("valid JSON");
    assert_eq!(v["lang"], "python");
    assert!(!out.contains("├──"), "{out}");
}

const RS_DOC: &str = "/// Does the thing.\n#[derive(Clone, Debug)]\npub struct Widget {\n    x: i32,\n}\n";
const PY_DOC: &str = "x = 1\n# Comment about foo.\ndef foo():\n    pass\n";
const PS_DOC: &str = "$configFileName = \"pp_settings.json\"\n$more = 1\n#0.3| Set Configuration\nif ($configFilePath) {\n    Write-Host ok\n}\n";

/// The line carrying `needle` in `out`, or "" when absent.
fn line_with<'a>(out: &'a str, needle: &str) -> &'a str {
    out.lines().find(|l| l.contains(needle)).unwrap_or("")
}

#[test]
fn standalone_comments_flag_on_rust() {
    let d = TempDir::new("scon-rs");
    let f = d.write("a.rs", RS_DOC);
    let on = run(&["--show-comments", "--standalone-comments", f.to_str().unwrap()]);
    assert_eq!(on.status.code(), Some(0), "{}", stderr(&on));
    let out = stdout(&on);
    assert!(out.contains("| /// Does the thing."), "{out}");
    assert!(!line_with(&out, "struct Widget").contains("//"), "{out}");
    let off = run(&["--show-comments", f.to_str().unwrap()]);
    let out = stdout(&off);
    assert!(!out.contains("| /// Does the thing."), "{out}");
    assert!(line_with(&out, "struct Widget").contains("// Does the thing."), "{out}");
}

#[test]
fn standalone_comments_flag_on_python_and_powershell() {
    let d = TempDir::new("scon-pyps");
    let py = d.write("a.py", PY_DOC);
    let on = run(&["--show-comments", "--standalone-comments", py.to_str().unwrap()]);
    let out = stdout(&on);
    assert!(out.contains("| # Comment about foo."), "{out}");
    assert!(!line_with(&out, "def foo").contains("//"), "{out}");
    let off = run(&["--show-comments", py.to_str().unwrap()]);
    let out = stdout(&off);
    assert!(line_with(&out, "def foo").contains("// Comment about foo."), "{out}");

    let ps = d.write("a.ps1", PS_DOC);
    let on = run(&["--show-comments", "--standalone-comments", ps.to_str().unwrap()]);
    let out = stdout(&on);
    assert!(out.contains("| #0.3| Set Configuration"), "{out}");
    assert!(!line_with(&out, "if ($configFilePath)").contains("//"), "{out}");
    let off = run(&["--show-comments", ps.to_str().unwrap()]);
    let out = stdout(&off);
    assert!(line_with(&out, "if ($configFilePath)").contains("// 0.3| Set Configuration"), "{out}");
}

#[test]
fn standalone_comments_flag_applies_in_tree_mode() {
    let d = TempDir::new("scon-tree");
    let f = d.write("a.rs", RS_DOC);
    let o = run(&["--tree", "--show-comments", "--standalone-comments", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(!out.contains("[1]") && !out.contains("[2]"), "{out}");
    assert!(out.contains("Does the thing."), "{out}");
    assert!(out.contains("struct Widget"), "{out}");
}

const LINE_RS: &str = "// Header comment.\nfn alpha() {\n    let a = 1;\n    let b = 2;\n}\n\nfn beta() {\n    let c = 3;\n}\n";

#[test]
fn line_single_shows_only_the_target_line() {
    let d = TempDir::new("line-single");
    let f = d.write("a.rs", LINE_RS);
    let o = run(&["line", "3", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    // The outline is the base view, with the requested line
    // inlined as code under its section. No context lines: only
    // the target shows.
    assert!(out.lines().next().unwrap().ends_with("a.rs"), "{out}");
    assert!(out.contains("L1-5 | fn alpha()"), "{out}");
    assert!(out.contains("L7-9 | fn beta()"), "{out}");
    assert!(out.contains("3 >       let a = 1;"), "{out}");
    assert!(!out.contains("  1 |"), "{out}");
    assert!(!out.contains("  2 |"), "{out}");
    assert!(!out.contains("  4 |"), "{out}");
    assert!(!out.contains("  5 |"), "{out}");
    // The code sits under its section: after `alpha`, before `beta`.
    let alpha = out.find("fn alpha()").unwrap();
    let code = out.find("3 >").unwrap();
    let beta = out.find("fn beta()").unwrap();
    assert!(alpha < code && code < beta, "{out}");
}

#[test]
fn line_list_highlights_each_target() {
    let d = TempDir::new("line-list");
    let f = d.write("a.rs", LINE_RS);
    let o = run(&["line", "3,8", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    // One outline, both targets marked `>`, each under its own section.
    assert!(out.contains("3 >       let a = 1;"), "{out}");
    assert!(out.contains("8 >       let c = 3;"), "{out}");
    let alpha = out.find("fn alpha()").unwrap();
    let first = out.find("3 >").unwrap();
    let beta = out.find("fn beta()").unwrap();
    let second = out.find("8 >").unwrap();
    assert!(alpha < first && first < beta && beta < second, "{out}");
    // Range: every line in it is a target.
    let o = run(&["line", "3-4", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("3 >       let a = 1;"), "{out}");
    assert!(out.contains("4 >       let b = 2;"), "{out}");
}

#[test]
fn line_out_of_range_and_bad_spec_exit_1() {
    let d = TempDir::new("line-err");
    let f = d.write("a.rs", LINE_RS);
    let o = run(&["line", "99", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "{}", stdout(&o));
    assert!(stderr(&o).contains("out of range"), "{}", stderr(&o));
    let o = run(&["line", "0", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("invalid line spec"), "{}", stderr(&o));
    let o = run(&["line", "5-2", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    // A range running past the end warns and shows what exists.
    let o = run(&["line", "8-99", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stderr(&o).contains("runs past the end"), "{}", stderr(&o));
    assert!(stdout(&o).contains("8 >"), "{}", stdout(&o));
}

#[test]
fn find_regex_literal_folder_and_no_match() {
    let d = TempDir::new("find-all");
    let a = d.write("sub/a.py", "def foo():\n    return 1\n\ndef bar():\n    return 2\n");
    let b = d.write("sub/b.py", "x = 1\n# def not-a-def\n");
    // Regex across a directory: each file with a match prints its
    // outline (like `line`), with the matching lines inlined under
    // their section, marked `>`.
    let o = run(&["find", "def \\w+", d.path.join("sub").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    // The header prints each file's path with the platform's
    // separator, so the expected tail is built with
    // `MAIN_SEPARATOR` rather than a hardcoded `/`.
    let sep = std::path::MAIN_SEPARATOR;
    assert!(out.contains(&format!("sub{sep}a.py")), "{out}");
    assert!(out.contains("L1-2 | def foo():"), "{out}");
    assert!(out.contains("1 >   def foo():"), "{out}");
    // `def bar()` starts on its own line (L4), not the blank line
    // above it (Round B fold fix: blank-only gaps do not extend a
    // section's start).
    assert!(out.contains("L4-5 | def bar():"), "{out}");
    assert!(out.contains("4 >   def bar():"), "{out}");
    assert!(out.contains(&format!("sub{sep}b.py")), "{out}");
    assert!(out.contains("L1-2 | x = 1"), "{out}");
    assert!(out.contains("2 >   # def not-a-def"), "{out}");
    // `--tree` renders the matches as detail lines under their section.
    let o = run(&["find", "--tree", "def \\w+", a.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("├──"), "{out}");
    assert!(out.contains("L1  > def foo():"), "{out}");
    assert!(out.contains("L4  > def bar():"), "{out}");
    // `-c/--context` (find-only) shows context lines around each
    // match, marked `|`; matches stay `>`. The context line here is
    // the `return 1` under `def foo()`.
    let o = run(&["find", "-c", "1", "def foo", a.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("1 >   def foo():"), "{out}");
    assert!(out.contains("2 |       return 1"), "{out}");
    // `line` does not take `-c` — the flag is find-only.
    let o = run(&["line", "1", a.to_str().unwrap(), "-c", "1"]);
    assert_eq!(o.status.code(), Some(2), "{}", stdout(&o));
    // Literal mode: a regex metacharacter is matched exactly.
    let o = run(&["find", "-F", "def (foo", a.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "{}", stdout(&o));
    assert!(stdout(&o).contains("no matches"), "{}", stdout(&o));
    let _ = b;
    // No matches: grep-style exit 1 with a clear message.
    let o = run(&["find", "zzz-no-such-thing", a.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).contains("no matches for 'zzz-no-such-thing'"), "{}", stdout(&o));
    // Invalid regex: usage error, exit 2, no panic.
    let o = run(&["find", "def (", a.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("invalid regex"), "{}", stderr(&o));
}

#[test]
fn line_default_drops_comments_but_inline_still_shows_them() {
    let d = TempDir::new("line-nocomments");
    let f = d.write("a.rs", LINE_RS);
    // By default comments are dropped from the outline, but the
    // inlined code is verbatim source: a comment target still
    // shows, marked `>`.
    let o = run(&["line", "1", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("1 >   // Header comment."), "{out}");
    // The outline's `alpha` line carries no comment annotation.
    let alpha = line_with(&out, "fn alpha()");
    assert!(alpha.starts_with('L'), "{alpha}");
    assert!(!alpha.contains("//"), "{alpha}");
    // `--show-comments` restores the annotation on the outline.
    let o = run(&["--show-comments", "line", "1", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    let alpha = line_with(&out, "fn alpha()");
    assert!(alpha.contains("// Header comment."), "{alpha}");
}

#[test]
fn line_outline_flags_work_after_subcommand() {
    let d = TempDir::new("line-globalflags");
    let f = d.write("a.rs", LINE_RS);
    // Outline-shaping flags are global, so they work after the
    // subcommand too (`rrg line 1 file --show-comments`), not just
    // before it: the annotation comes back.
    let o = run(&["line", "1", f.to_str().unwrap(), "--show-comments"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("1 >   // Header comment."), "{out}");
    let alpha = line_with(&out, "fn alpha()");
    assert!(alpha.starts_with('L'), "{alpha}");
    assert!(alpha.contains("// Header comment."), "{alpha}");
    // `-d` after the subcommand also works (depth 2 shows the
    // `beta` child folded at depth 1 as its own line).
    let o = run(&["line", "1", f.to_str().unwrap(), "-d", "2"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains("L7-9 | fn beta()"), "{}", stdout(&o));
}

#[test]
fn line_tree_shows_inline_lines_as_details() {
    let d = TempDir::new("line-tree");
    let f = d.write("a.rs", LINE_RS);
    // `--tree line` renders the tree, with the requested line as a
    // detail under its section (`>` marker, range-first, in the
    // tree's own detail layout — not the numbered format).
    let o = run(&["--tree", "line", "3", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("├──"), "{out}");
    assert!(!out.contains("L1-5 |"), "{out}");
    assert!(out.contains("L3  >     let a = 1;"), "{out}");
    // `--tree` also works after the subcommand (it is global now).
    let o = run(&["line", "3", f.to_str().unwrap(), "--tree"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains("L3  >     let a = 1;"), "{}", stdout(&o));
}

#[test]
fn inline_declaration_line_attaches_to_its_section() {
    // A class and its first child fold the same header comment, so
    // both ranges start on the comment line. The class's own
    // declaration line must inline under the class, before the
    // constructor — not under the constructor (the deepest section
    // containing the line by range start).
    let d = TempDir::new("inline-decl");
    let f = d.write(
        "a.js",
        "/** A line item. */\nclass Item {\n  constructor() {\n  }\n  reserve() {\n  }\n}\n",
    );
    let o = run(&["line", "2", f.to_str().unwrap(), "-d", "2"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    let decl = out.find("2 >   class Item {").expect("inline decl line");
    let ctor = out.find("constructor()").expect("constructor line");
    assert!(decl < ctor, "{out}");
    // Same for `find`, in both views.
    let o = run(&["find", "class Item", f.to_str().unwrap(), "-d", "2"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    let decl = out.find("2 >   class Item {").expect("inline decl line");
    let ctor = out.find("constructor()").expect("constructor line");
    assert!(decl < ctor, "{out}");
    let o = run(&["find", "--tree", "class Item", f.to_str().unwrap(), "-d", "2"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    let decl = out.find("L2  > class Item {").expect("inline decl line");
    let ctor = out.find("constructor()").expect("constructor line");
    assert!(decl < ctor, "{out}");
}

#[test]
fn line_depth_two_interleaves_code_with_children() {
    let d = TempDir::new("line-depth2");
    let f = d.write(
        "a.py",
        "class Parser:\n    def __init__(self, src):\n        self.src = src\n\n    marker = 1\n\n    def next_token(self):\n        return None\n",
    );
    // Target range 3-7 spans `__init__` and the class-level line
    // after it. The code must read in source order: `__init__`'s
    // lines first, then the class-level lines, then `next_token`.
    let o = run(&["-d", "2", "line", "3-7", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("3 >             self.src = src"), "{out}");
    // `marker = 1` is a class attribute, so since Round C it is
    // its own `assignment` section at depth 2 — its inlined line
    // sits one level deeper than when it was bare code under the
    // class.
    assert!(out.contains("5 >         marker = 1"), "{out}");
    assert!(out.contains("7 >         def next_token(self):"), "{out}");
    let init = out.find("def __init__").unwrap();
    let marker = out.find("5 >").unwrap();
    let next = out.find("def next_token").unwrap();
    assert!(init < marker && marker < next, "{out}");
}

// ---------------------------------------------------------------------
// `--comments`
// ---------------------------------------------------------------------

const COMMENTS_PY: &str = "# 1. Alpha\nx = 1\n# 1.1 Beta\ny = 2\n# 2. Gamma\nz = 3\n";

/// The comment section of `out`: everything from the `comments:`
/// delimiter to the end.
fn comment_section(out: &str) -> &str {
    let pos = out.find("comments:\n").expect("comments delimiter");
    &out[pos + "comments:\n".len()..]
}

#[test]
fn comments_flag_appends_comment_section_after_structure() {
    let d = TempDir::new("comments-append");
    let f = d.write("a.py", COMMENTS_PY);
    let o = run(&["--comments", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stderr(&o).is_empty(), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    // Structural outline first (the assignments), then the
    // delimiter, then the comment rows — roots only at depth 1.
    let struct_part = &out[..out.find("comments:\n").unwrap()];
    assert!(struct_part.contains("x = 1"), "{out}");
    let comments = comment_section(&out);
    assert!(comments.contains("L1-4 | 1. Alpha"), "{out}");
    assert!(comments.contains("L5-6 | 2. Gamma"), "{out}");
    assert!(!comments.contains("1.1 Beta"), "{out}");
    // Depth 2 shows the nested child, indented.
    let o = run(&["--comments", "-d", "2", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(comment_section(&stdout(&o)).contains("L3-4 |   1.1 Beta"), "{}", stdout(&o));
}

#[test]
fn comments_flag_off_has_no_comment_section() {
    let d = TempDir::new("comments-off");
    let f = d.write("a.py", COMMENTS_PY);
    let o = run(&[f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(!stdout(&o).contains("comments:"), "{}", stdout(&o));
}

#[test]
fn comments_json_carries_comment_sections_and_absent_when_off() {
    let d = TempDir::new("comments-json");
    let f = d.write("a.py", COMMENTS_PY);
    let o = run(&["--comments", "--json", "-d", "2", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v: serde_json::Value =
        serde_json::from_str(&stdout(&o)).expect("valid JSON");
    let comments = v["comments"].as_array().expect("comments array");
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0]["kind"], "comment");
    assert_eq!(comments[0]["description"], "1. Alpha");
    assert_eq!(comments[0]["start_line"], 1);
    assert_eq!(comments[0]["children"][0]["description"], "1.1 Beta");
    assert_eq!(comments[1]["description"], "2. Gamma");
    // No stats block for comments, and no `comments` field at all
    // when the flag is off.
    assert!(v.get("stats").is_some(), "structural stats stay");
    let o = run(&["--json", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v: serde_json::Value =
        serde_json::from_str(&stdout(&o)).expect("valid JSON");
    assert!(v.get("comments").is_none(), "{}", stdout(&o));
}

#[test]
fn comments_unsupported_language_notice_exit_0() {
    let d = TempDir::new("comments-unsupported");
    let f = d.write("a.json", "{\"a\": 1}\n");
    let o = run(&["--comments", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    // Empty comment section (delimiter only), structural outline
    // intact, and the notice on stderr.
    assert!(out.contains("comments:\n"), "{out}");
    assert!(comment_section(&out).trim().is_empty(), "{out}");
    assert!(out.contains("{\"a\": 1}"), "{out}");
    assert!(
        stderr(&o).contains("comments: no comment profile for json — not supported yet"),
        "stderr: {}",
        stderr(&o)
    );
}

#[test]
fn comments_multiple_files_each_get_a_section() {
    let d = TempDir::new("comments-multi");
    let a = d.write("a.py", COMMENTS_PY);
    let b = d.write("b.py", "# Solo\nx = 1\n");
    let o = run(&["--comments", a.to_str().unwrap(), b.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert_eq!(out.matches("comments:\n").count(), 2, "{out}");
    assert!(out.contains("1. Alpha"), "{out}");
    assert!(out.contains("Solo"), "{out}");
}

#[test]
fn comments_tree_mode_renders_comment_tree() {
    let d = TempDir::new("comments-tree");
    let f = d.write("a.py", COMMENTS_PY);
    let o = run(&["--comments", "--tree", "-d", "2", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    let comments = comment_section(&out);
    assert!(comments.contains("├── 1. Alpha"), "{out}");
    assert!(comments.contains("│   └── 1.1 Beta"), "{out}");
    assert!(comments.contains("└── 2. Gamma"), "{out}");
    // The structural tree stays a tree (no numbered rows).
    let struct_part = &out[..out.find("comments:\n").unwrap()];
    assert!(!struct_part.contains("L1-2 |"), "{out}");
}

#[test]
fn comments_markdown_uses_headings() {
    let d = TempDir::new("comments-md");
    let f = d.write(
        "a.md",
        "# Title\n\nintro text\n\n## Sub one\n\nbody one\n\n## Sub two\n\nbody two\n",
    );
    let o = run(&["--comments", "-d", "2", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stderr(&o).is_empty(), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    let comments = comment_section(&out);
    assert!(comments.contains("Title"), "{out}");
    assert!(comments.contains("Sub one"), "{out}");
    assert!(comments.contains("Sub two"), "{out}");
    // Prose leaves are not comment sections.
    assert!(!comments.contains("intro text"), "{out}");
}

#[test]
fn comments_empty_and_comment_only_files() {
    let d = TempDir::new("comments-edge");
    let empty = d.write("empty.py", "");
    let o = run(&["--comments", empty.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains("comments:\n"), "{}", stdout(&o));
    let only = d.write("only.py", "# Just a comment\n");
    let o = run(&["--comments", only.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(comment_section(&stdout(&o)).contains("Just a comment"), "{}", stdout(&o));
}

#[test]
fn comments_crlf_file_keeps_line_numbers() {
    let d = TempDir::new("comments-crlf");
    let f = d.write_bytes("a.py", b"# First\r\nx = 1\r\n# Second\r\ny = 2\r\n");
    let o = run(&["--comments", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    let comments = comment_section(&out);
    assert!(comments.contains("L1-2 | First"), "{out}");
    assert!(comments.contains("L3-4 | Second"), "{out}");
}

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

fn run_env(args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(rrg_bin());
    cmd.args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("rrg binary must run")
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
    assert!(out.contains("a.py  python  8L"), "{out}");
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
    assert!(out.contains("8L"));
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
    assert!(out.contains("L2-3 |   fn greet(self):"), "{out}");
}

#[test]
fn file_literally_named_3_is_a_path_not_depth() {
    let d = TempDir::new("named3");
    d.write("3", "hello\nworld\n");
    // `rrg 3` inside the dir: "3" exists as a file, so it stays a path.
    let o = run_in(&d.path, &["3"]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("3  unknown  2L"), "{out}");
    assert!(out.contains("L1-2 | text hello"), "{out}");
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
    assert!(stdout(&o).contains("a.py  python"), "{}", stdout(&o));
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
fn json_output_is_valid_and_carries_tier_and_ids() {
    let d = TempDir::new("json");
    let f = d.write("a.py", PY);
    let o = run(&["--json", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    let v: serde_json::Value = serde_json::from_str(out.trim()).expect("valid JSON");
    assert_eq!(v["tier"], "treesitter");
    assert_eq!(v["lang"], "python");
    assert_eq!(v["sections"][0]["id"], 1);
    assert!(v["hash"].as_str().unwrap().len() == 6);
    assert!(v["stats"]["total_sections"].as_u64().unwrap() >= 3);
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
    let o = run(&["--lang", "python", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert!(stdout(&o).contains("python"), "{}", stdout(&o));
}

#[test]
fn minified_file_is_one_opaque_section() {
    let d = TempDir::new("minified");
    let long = "x".repeat(20_000);
    let f = d.write("a.js", &long);
    let o = run(&[f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(out.contains("minified"), "{out}");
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

// ---------------------------------------------------------------------
// `get`
// ---------------------------------------------------------------------

#[test]
fn get_exact_range_with_line_numbers() {
    let d = TempDir::new("get1");
    let f = d.write("a.py", PY);
    // [2] is `def foo():` L3-5 (see outline: ids 1=import, 2=foo).
    let o = run(&["get", f.to_str().unwrap(), "2"]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("---"), "{out}");
    assert!(out.contains("3 | def foo():"), "{out}");
    assert!(out.contains("5 |     return x"), "{out}");
    assert!(!out.contains("1 |"), "{out}");
}

#[test]
fn get_raw_removes_prefixes_and_context_adds_lines() {
    let d = TempDir::new("getraw");
    let f = d.write("a.py", PY);
    let o = run(&["get", "--raw", f.to_str().unwrap(), "2"]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(out.contains("def foo():"), "{out}");
    assert!(!out.contains(" | "), "{out}");
    let o2 = run(&["get", "--context", "1", f.to_str().unwrap(), "2"]);
    assert_eq!(o2.status.code(), Some(0));
    let out2 = stdout(&o2);
    // One line before (blank L2) and one after (blank L6).
    assert!(out2.contains("2 |"), "{out2}");
    assert!(out2.contains("6 |"), "{out2}");
}

#[test]
fn get_multiple_ids_in_order_and_descendant_inclusive() {
    let d = TempDir::new("getmulti");
    let f = d.write("a.py", PY);
    // Tier 1 ids: 1 = import, 2 = def foo (L3-5), 3 = def bar (L7-8);
    // ask in reverse order.
    let o = run(&["get", f.to_str().unwrap(), "3", "2"]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    let pbar = out.find("def bar():").unwrap();
    let pfoo = out.find("def foo():").unwrap();
    assert!(pbar < pfoo, "{out}");
    // Descendant-inclusive: fetching foo also returns its body lines.
    assert!(out.contains("return x"), "{out}");
    assert_eq!(out.matches("--- ").count(), 2, "{out}");
}

#[test]
fn get_unknown_id_errors_with_valid_range_exit_1() {
    let d = TempDir::new("getbad");
    let f = d.write("a.py", PY);
    let o = run(&["get", f.to_str().unwrap(), "99"]);
    assert_eq!(o.status.code(), Some(1));
    let err = stderr(&o);
    assert!(err.contains("id 99 not found"), "{err}");
    assert!(err.contains("valid ids: 1-"), "{err}");
    // A good id alongside a bad one still prints, exit stays 1.
    let o2 = run(&["get", f.to_str().unwrap(), "2", "99"]);
    assert_eq!(o2.status.code(), Some(1));
    assert!(stdout(&o2).contains("def foo():"), "{}", stdout(&o2));
}

#[test]
fn get_path_hash_id_parsing() {
    let d = TempDir::new("gethashid");
    let f = d.write("a.py", PY);
    let arg = format!("{}#2", f.to_str().unwrap());
    let o = run(&["get", &arg]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(stdout(&o).contains("def foo():"), "{}", stdout(&o));
}

#[test]
fn get_stale_hash_warns_but_still_prints() {
    let d = TempDir::new("getstale");
    let f = d.write("a.py", PY);
    let o = run(&["get", "--hash", "000000", f.to_str().unwrap(), "2"]);
    assert_eq!(o.status.code(), Some(0));
    let err = stderr(&o);
    assert!(err.contains("hash mismatch"), "{err}");
    assert!(err.contains("ids may be stale"), "{err}");
    assert!(stdout(&o).contains("def foo():"), "{}", stdout(&o));
    // Matching hash: no warning. The hash is observed via `--json`
    // (the text header no longer shows it).
    let json = stdout(&run(&["--json", f.to_str().unwrap()]));
    let hash = json
        .split("\"hash\":\"")
        .nth(1)
        .unwrap()
        .chars()
        .take(6)
        .collect::<String>();
    let o2 = run(&["get", "--hash", &hash, f.to_str().unwrap(), "2"]);
    assert_eq!(o2.status.code(), Some(0));
    assert!(!stderr(&o2).contains("hash mismatch"), "{}", stderr(&o2));
}

#[test]
fn get_missing_file_exit_1() {
    let o = run(&["get", "no-such.py", "1"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("ERROR"), "{}", stderr(&o));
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
    // header (2,000 single-line fns = 4,000 lines).
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("a.rs  rust  4000L"), "{line}");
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
    assert!(out.contains("  text  0L"), "{out}");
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
    assert_eq!(stdout(&o).matches("python").count(), 300, "{}", stdout(&o).lines().count());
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
    let o = run(&["--ids", "--max-file-bytes", "10000000", "-d", "1990", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("[1990]"), "{out}");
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
    assert!(out.contains("minified"), "{out}");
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
    assert!(stdout(&o).contains("good.py  python"), "{}", stdout(&o));
}

#[test]
fn tree_mode_has_no_ids_and_draws_branches() {
    let d = TempDir::new("tree");
    let f = d.write("a.py", PY);
    let o = run(&["--tree", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    // No `[N]` section ids anywhere in tree mode.
    assert!(!out.contains("[1]") && !out.contains("[2]"), "{out}");
    // Tree-drawing characters and the file title line are present.
    assert!(out.contains("├──") || out.contains("└──"), "{out}");
    assert!(out.lines().next().unwrap().starts_with("a.py"), "{out}");
    // The --ids format for the same file does carry ids.
    let o2 = run(&["--ids", f.to_str().unwrap()]);
    assert!(stdout(&o2).contains("[1]"));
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

#[test]
fn tree_mode_get_still_addresses_sections_by_id() {
    let d = TempDir::new("treeget");
    let f = d.write("a.py", PY);
    // `get` is unaffected by the tree flag: it addresses the default
    // numbered ids (here section 1, the import).
    let o = run(&["get", f.to_str().unwrap(), "1"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stdout(&o).contains("import os"), "{}", stdout(&o));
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
    let on = run(&["--standalone-comments", f.to_str().unwrap()]);
    assert_eq!(on.status.code(), Some(0), "{}", stderr(&on));
    let out = stdout(&on);
    assert!(out.contains("| comment /// Does the thing."), "{out}");
    assert!(!line_with(&out, "struct Widget").contains("//"), "{out}");
    let off = run(&[f.to_str().unwrap()]);
    let out = stdout(&off);
    assert!(!out.contains("| comment /// Does the thing."), "{out}");
    assert!(line_with(&out, "struct Widget").contains("// Does the thing."), "{out}");
}

#[test]
fn standalone_comments_flag_on_python_and_powershell() {
    let d = TempDir::new("scon-pyps");
    let py = d.write("a.py", PY_DOC);
    let on = run(&["--standalone-comments", py.to_str().unwrap()]);
    let out = stdout(&on);
    assert!(out.contains("| comment # Comment about foo."), "{out}");
    assert!(!line_with(&out, "fn foo").contains("//"), "{out}");
    let off = run(&[py.to_str().unwrap()]);
    let out = stdout(&off);
    assert!(line_with(&out, "fn foo").contains("// Comment about foo."), "{out}");

    let ps = d.write("a.ps1", PS_DOC);
    let on = run(&["--standalone-comments", ps.to_str().unwrap()]);
    let out = stdout(&on);
    assert!(out.contains("| comment #0.3| Set Configuration"), "{out}");
    assert!(!line_with(&out, "if ($configFilePath)").contains("//"), "{out}");
    let off = run(&[ps.to_str().unwrap()]);
    let out = stdout(&off);
    assert!(line_with(&out, "if ($configFilePath)").contains("// 0.3| Set Configuration"), "{out}");
}

#[test]
fn standalone_comments_flag_applies_in_tree_mode() {
    let d = TempDir::new("scon-tree");
    let f = d.write("a.rs", RS_DOC);
    let o = run(&["--tree", "--standalone-comments", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(!out.contains("[1]") && !out.contains("[2]"), "{out}");
    assert!(out.contains("Does the thing."), "{out}");
    assert!(out.contains("struct Widget"), "{out}");
}

const LINE_RS: &str = "// Header comment.\nfn alpha() {\n    let a = 1;\n    let b = 2;\n}\n\nfn beta() {\n    let c = 3;\n}\n";

#[test]
fn line_single_shows_target_with_default_context() {
    let d = TempDir::new("line-single");
    let f = d.write("a.rs", LINE_RS);
    let o = run(&["line", "3", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    // The outline is the base view, with the requested lines
    // inlined as code under their section.
    assert!(out.contains("a.rs  rust  9L"), "{out}");
    assert!(out.contains("L1-5 | fn alpha()"), "{out}");
    assert!(out.contains("L7-9 | fn beta()"), "{out}");
    // The target line is marked `>`, two context lines each side.
    assert!(out.contains("3 >     let a = 1;"), "{out}");
    assert!(out.contains("1 | // Header comment."), "{out}");
    assert!(out.contains("5 | }"), "{out}");
    assert!(!out.contains("  6 |"), "{out}");
    assert!(!out.contains("  7 |"), "{out}");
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
    assert!(out.contains("3 >     let a = 1;"), "{out}");
    assert!(out.contains("8 >     let c = 3;"), "{out}");
    let alpha = out.find("fn alpha()").unwrap();
    let first = out.find("3 >").unwrap();
    let beta = out.find("fn beta()").unwrap();
    let second = out.find("8 >").unwrap();
    assert!(alpha < first && first < beta && beta < second, "{out}");
    // Range: every line in it is a target.
    let o = run(&["line", "3-4", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("3 >     let a = 1;"), "{out}");
    assert!(out.contains("4 >     let b = 2;"), "{out}");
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
fn line_context_flag_and_config() {
    let d = TempDir::new("line-ctx");
    let f = d.write("a.rs", LINE_RS);
    // Flag: zero context shows only the target line.
    let o = run(&["line", "--context", "0", "3", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("3 >"), "{out}");
    // Negative checks use the indented code-line form (`  2 |`),
    // so they don't match the outline ranges (`L1-5 |`).
    assert!(!out.contains("  2 |"), "{out}");
    assert!(!out.contains("  4 |"), "{out}");
    // Config file via RRG_CONFIG: line_context=1, find_context=0.
    let cfg = d.write("config.toml", "line_context = 1\nfind_context = 0\n");
    let o = run_env(
        &["line", "3", f.to_str().unwrap()],
        &[("RRG_CONFIG", cfg.to_str().unwrap())],
    );
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("2 | fn alpha() {"), "{out}");
    assert!(out.contains("4 |     let b = 2;"), "{out}");
    assert!(!out.contains("  1 |"), "{out}");
    assert!(!out.contains("  5 |"), "{out}");
    // The flag overrides the config value.
    let o = run_env(
        &["line", "--context", "0", "3", f.to_str().unwrap()],
        &[("RRG_CONFIG", cfg.to_str().unwrap())],
    );
    assert!(!stdout(&o).contains("2 |"), "{}", stdout(&o));
    // find_context is separate from line_context: find uses 0.
    let o = run_env(
        &["find", "let a", f.to_str().unwrap()],
        &[("RRG_CONFIG", cfg.to_str().unwrap())],
    );
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("3 >"), "{out}");
    assert!(!out.contains("2 |"), "{out}");
    assert!(!out.contains("4 |"), "{out}");
}

#[test]
fn find_regex_literal_folder_and_no_match() {
    let d = TempDir::new("find-all");
    let a = d.write("sub/a.py", "def foo():\n    return 1\n\ndef bar():\n    return 2\n");
    let b = d.write("sub/b.py", "x = 1\n# def not-a-def\n");
    // Regex across a directory: matches grouped by file.
    let o = run(&["find", "def \\w+", d.path.join("sub").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("a.py L1, L4"), "{out}");
    assert!(out.contains("1 > def foo():"), "{out}");
    assert!(out.contains("4 > def bar():"), "{out}");
    assert!(out.contains("b.py L2"), "{out}");
    assert!(out.contains("2 > # def not-a-def"), "{out}");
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
fn line_no_comments_still_shows_comment_lines() {
    let d = TempDir::new("line-nocomments");
    let f = d.write("a.rs", LINE_RS);
    // `--no-comments` hides comments from the outline, but the
    // inlined code is verbatim source: a comment target still
    // shows, marked `>`.
    let o = run(&["--no-comments", "line", "1", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("1 > // Header comment."), "{out}");
    // The outline's `alpha` line carries no comment annotation.
    let alpha = line_with(&out, "fn alpha()");
    assert!(alpha.starts_with('L'), "{alpha}");
    assert!(!alpha.contains("//"), "{alpha}");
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
    assert!(out.contains("3 >         self.src = src"), "{out}");
    assert!(out.contains("5 >     marker = 1"), "{out}");
    assert!(out.contains("7 >     def next_token(self):"), "{out}");
    let init = out.find("fn __init__").unwrap();
    let marker = out.find("5 >").unwrap();
    let next = out.find("fn next_token").unwrap();
    assert!(init < marker && marker < next, "{out}");
}

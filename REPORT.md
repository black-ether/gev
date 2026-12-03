# REPORT.md — rrg final report (P6, 2026-11-30)

`rrg` is a fast, language-agnostic code-outline CLI in Rust: it prints a
folded, numbered outline of source files (structure, comments, line
ranges) so a small language model (0.3B–2B) can navigate code it cannot
read whole, and `rrg get` fetches a section by number. This report
closes the project (P0–P6). Every number below traces to a file under
`results/`, `bench/`, or a test run performed in P6; each table cites
its source. Nothing here is quoted from memory.

## 1. Executive summary

- **Verdict: the tool works as specified; the end-task result is a
  model finding, not a tool failure.** All 140 tests pass; both
  numeric performance targets pass (cold-start p95 13.63 ms vs
  < 20 ms; peak RSS ≤ 33.9 MiB vs < 100 MiB).
- Tier 1 (tree-sitter, 21 grammars) outlines the corpus with a
  0.58% synthetic-gap share and 99.3% of definition sections
  re-parsing clean standalone. Tier 2 profiles agree with tier 1
  at F1 0.80 (depth 1, all sections) vs 0.25 for the generic tier.
- Depth-1 outlines cost 16.7% of file tokens overall (8–12% on
  C/Python/Rust), but cost *more* than the file on data files at
  depth 3 (YAML 1.22×, HTML 1.29×).
- End-task selection (E6, 42 queries): a BM25 selector over
  outlines scores hit@5 0.810 (test 0.844); the real 0.5B LLM
  scores **0/20** — pure position bias, returning the first
  file's first sections on every query. BM25 on the same outlines
  gets hit@1 0.50–0.67, so the outlines carry the signal and the
  model cannot use it in this setup.
- The one real tier-1 error found in evaluation (a Rust doc
  comment orphaned by a `#[derive]` attribute) was **fixed in
  P6** with a focused change plus a regression test; 140 tests
  pass and the clean-checkout verification reproduces the build.

## 2. Environment and honesty block

- **Hardware:** 1.5-core shared cell, 6 GiB memory cap, `nproc`
  reports 4 (shared CPUs, not dedicated cores), no GPU, 138 GB
  disk free. All timings were measured on this cell; shared-cell
  noise is reported as spread, not hidden (see §5 — one P5
  cold-start run was contaminated by a concurrent 469 MB model
  download and is reported, not hidden).
- **OS:** Linux, Ubuntu 24.04 noble.
- **Toolchain:** cargo/rustc **1.100.0** (stable; build/test
  toolchain); Rust nightly **1.102.0-nightly** (fuzz only);
  hyperfine **2.0.0**; proptest **1.12.0** (dev-dependency);
  cargo-fuzz **0.13.2**; samply **0.13.1** (installed but
  **cannot run** — see below); universal-ctags **5.9.0** (2021
  build); llama.cpp **b12855**; model Qwen2.5-Coder-0.5B-Instruct
  Q4_K_M, 491,400,064 bytes, sha256
  `1d9614638d18024d0fbb36575a15f1302a3adf044df10345688ec4f6e1c4ff32`.
- **Grammars actually built (21):** rust, python, javascript,
  typescript (also `.tsx`), go, c, cpp, java, csharp, ruby, php,
  swift, scala, haskell, lua, r, shell (bash), zig, dart, elixir,
  erlang. **Dropped (3):** clojure, kotlin, perl — each grammar
  crate conflicts with the pinned tree-sitter core 0.27.2 (see
  DECISION.md P2); all three have Tier 2 profiles instead.
- **Profiles only (no grammar, 8):** perl, kotlin, clojure,
  julia, make, dockerfile, hcl/terraform, protobuf. Total
  profiles shipped: 18 (10 overlapping tier-1 languages + 8).
- **E6 real vs mocked:** the mock selector (BM25 over outlines)
  always ran, on all 42 queries. The real-LLM leg genuinely ran
  via llama-server with a GBNF output grammar (variant C,
  27/27 parses valid) — its 0/20 is a model-capability finding,
  not a missing run. The LLM leg used a reduced 5-file candidate
  set (not the mock's 10-file set) because 10-file depth-2
  outlines do not fit an 8k context; the mock was re-run on the
  same 5-file sets for a matched comparison.
- **Could not be run:** `perf`/samply profiling — samply needs
  `/proc/sys/kernel/perf_event_paranoid` ≤ 1; it is 4 and `/proc`
  is read-only, and no system setting may be modified. Profiling
  was done with manual timing spans (`RRG_TIMING=1`) instead.
  No other planned measurement is missing.

## 3. Architecture summary

Three tiers produce one common section model; tier selection is a
cascade, profiles and overrides are data, not code.

```text
                    +------------------+
                    |  CLI (clap)      |  rrg [PATH]... [DEPTH] / rrg get
                    |  src/cli.rs      |  exit 0/1/2; stdout = outline,
                    +--------+---------+  stderr = notices/stats/errors
                             |
              +--------------+--------------+
              |  detect (extension / filename / shebang / content sniff)
              |  src/detect.rs
              +--------------+--------------+
                             |
              +--------------v--------------+
              |  tier cascade (auto)        |
              |                             |
              |  tier 1 tree-sitter  ----+  21 grammars, src/tier1.rs
              |    | fallback (error-     |  + src/overrides.toml (data:
              |    | share / no-sections  |  name/body fields, extra rules)
              |    v  / timeout)          |
              |  tier 2 TOML profiles ---+  18 profiles, src/tier2.rs
              |    | fallback (no          |  embedded at build time
              |    | profile)              |  (build.rs), lazy-loaded
              |    v                       |
              |  tier 3 generic ---------+  indent + paragraphs +
              |                            headings, src/tier3.rs
              +--------------+--------------+
                             |
              +--------------v--------------+
              |  shared rules (src/rules.rs)|
              |  normalize, comment/license |
              |  handling, split (>150      |
              |  lines) / merge (runs of    |
              |  1-line sections), FNV-1a   |
              |  content hash, partition    |
              |  verification               |
              +--------------+--------------+
                             |
              +--------------v--------------+
              |  output (src/output.rs)     |
              |  text (46-col padded,       |
              |  (+N) folding) / JSONL      |
              |  --stats on stderr          |
              +-----------------------------+
   rayon parallel walk (src/cli.rs, `ignore` crate) feeds the
   cascade per file; each file's outlining is `catch_unwind`
   isolated, so one bad file reports ERROR and the run continues.
```

Module sizes (`wc -l`, P6): `tier1.rs` 1,795, `tier2.rs` 2,040,
`tier3.rs` 1,041, `cli.rs` 916, `rules.rs` 641, `model.rs` 431,
`detect.rs` 428, `output.rs` 416, `timing.rs` 57, `main.rs` 8,
`lib.rs` 15. Key invariants: the refined partition invariant
(every non-blank line covered exactly once, by a leaf or as a
header/trailer line of an ancestor); ids are per-file pre-order
and stable across depths; a single-line definition is not a
tier-1 section (ASSUMPTIONS.md 33); parse timeout is 5 s via a
progress callback (tree-sitter 0.27 has no `set_timeout_micros`).

## 4. Test results

P6 run, `cargo test`, HEAD (commit `e414c49`): **140 passed,
0 failed.**

| Suite | Tests | Result |
|---|---|---|
| unit (`src/`, lib target) | 97 | pass |
| CLI integration (`tests/cli.rs`) | 38 | pass |
| property (`tests/property.rs`, proptest) | 4 | pass |
| golden snapshots (`tests/snapshots.rs`, 18 fixtures) | 1 | pass |
| **Total** | **140** | **pass** |

Property-test case counts: tier 3 1,000 cases; tier 1 / random
bytes / rendering 256 each. The fuzz target (`fuzz/`,
cargo-fuzz on nightly, bounded `-max_total_time=120
-max_len=4096`) exists and checks the same invariants as the
property tests; no fuzz exec counts were recorded in P4/P5, and
no fuzz run was re-executed in P6 — see §9. No test failed at
any HEAD from P0 to P6; every failure below was found *during* a
phase and fixed before its commit.

Bugs found and fixed during P0–P5 (with evidence):

| # | Bug | Phase / evidence |
|---|---|---|
| 1 | tree-sitter end lines off by one at trailing newlines (node end past `\n`) | P2; `node_end_line` correction (DECISION.md P2) |
| 2 | Wrapper nodes stretching sections (Scala `template_body` stretched a lone method to the whole class) | P2; body containers excluded from wrappers |
| 3 | `--stats` run total hardcoded `tier=generic` | P2; total now common-or-`Mixed` (ASSUMPTIONS.md 44) |
| 4 | Tier-3 recursion overflowed on 10,000-level nesting | P4; iterative rewrite, output byte-identical |
| 5 | `output.rs` rendering recursed once per depth; `descendant_count` recursed | P4; iterative |
| 6 | A panicking file aborted the whole run | P4; per-tier + outer `catch_unwind`, run continues with exit 1 |
| 7 | Eager profile loading cost ~10 ms on every run | P4; lazy `OnceLock` load (see §5) |
| 8 | E1 first run reported precision 1.0 for empty generic `defs` sets | P5; corrected to n/a (ASSUMPTIONS.md 63) |
| 9 | E4 separator regex missed 2,081 single-line sections (7.3%) | P5; fixed and re-run, 0 unfetched (ASSUMPTIONS.md 64) |
| 10 | E6 first LLM run listed the GT file first (positional leak, h@5 0.167 artifact) | P5; runs re-done with shuffled order, seed 7 |
| 11 | E7 first run used auto ids for all conditions, collapsing profile/generic to ~0.07 | P5; discarded, re-run with per-condition GT |
| 12 | Rust doc comment + `#[derive]` orphaned as a gap leaf (E1 hand-check #33) | **P6; fixed** — see §7 |

P6 fix detail (bug 12): reproduced on
`eval/corpus/ripgrep/crates/searcher/src/testutil.rs` with the P5
binary (`[2] code L16-23` orphaned, struct at L24). Root cause:
tree-sitter keeps a Rust `attribute_item` as a sibling of its
item, so `attach_comment` looked for a comment ending exactly at
`start_line - 1` and found the attribute line instead. Fix, in
`src/tier1.rs::attach_comment` only: skip contiguous single-line
`#[...]` lines immediately above a candidate before the comment
walk, and extend the section range to the first attribute line
even with no comment. Verified on the real file: `RegexMatcher`
now L16–28 with its comment, `TesterConfig` L680–687 (was L681),
`mod tests` L726–797 (was L727). One regression test added
(`rust_doc_comment_with_derive_attribute_attaches`); snapshots
unchanged (no fixture uses `#[derive]`). Accepted limits:
multi-line attributes are not skipped; a single-line tuple
struct (`struct KitchenSink(Vec<u8>);`) is still not a section
under the standing single-line rule, so its doc comment remains
a gap leaf by design.

## 5. Performance

Method (source: `bench/bench-p4.md`, `bench/bench-p5.md`):
hyperfine, fresh process per iteration, warmup + runs, p95 from
exported JSON times (never single-run timings). Peak RSS via a
Python `wait4`/`ru_maxrss` wrapper (`/usr/bin/time` is not
installed). Directory corpus: flask + preact as actually walked
by `rrg` — **503 files, 102,765 lines, 3.21 MB**. Consolidated
numbers: source `results/benchmark.csv`.

### 5.1 Cold start (single 1,000-line file, `bench/data/file1000.py`, n=30)

| Run | Mean | Median | p95 | Min | Max | Target p95 < 20 ms |
|---|---|---|---|---|---|---|
| P4 before lazy-profile fix | 25.97 ms | 24.27 ms | 34.83 ms | — | — | FAIL |
| P4 after fix | 13.85 ms | 12.89 ms | 17.53 ms | 12.41 ms | 27.97 ms | PASS |
| P5 first run (contaminated) | 19.60 ms | 17.21 ms | 34.21 ms | 12.83 ms | 42.87 ms | FAIL |
| **P5 clean re-run** | **12.95 ms** | **12.76 ms** | **13.63 ms** | 12.46 ms | 16.91 ms | **PASS** |

The P5 first run overlapped the E6 model download (469 MB
through the egress proxy) and is reported rather than hidden;
the clean re-run is the P5 number. No code changed between P4
and P5, so no change was expected — and none was found once the
contamination is removed.

### 5.2 100k LOC directory throughput (n=10 each; source: `results/benchmark.csv`, P5)

| Tier | 1 thread | 2 threads | 4 threads |
|---|---|---|---|
| treesitter | 0.885 s, 116,135 LOC/s | 0.593 s, 173,266 LOC/s | 0.606 s, 169,453 LOC/s |
| profile | 0.224 s, 458,422 LOC/s | 0.159 s, 646,627 LOC/s | 0.170 s, 604,390 LOC/s |
| generic | 0.205 s, 501,498 LOC/s | 0.130 s, 789,869 LOC/s | 0.140 s, 734,536 LOC/s |

P4 for comparison: treesitter 0.855/0.636/0.650 s; profile
0.223/0.168/0.191 s; generic 0.196/0.157/0.150 s. All P5
numbers are within run-to-run noise of P4. 2 threads beat 4 on
this shared cell (contention); no dedicated-core scaling is
claimed — only the 1/2/4 counts actually measured. No
throughput target is set, so no pass/fail is claimed here.

### 5.3 Peak RSS, `get` latency, binary size

| Metric | P5 | P4 | Target | Verdict |
|---|---|---|---|---|
| RSS treesitter | 33.9 MiB | 32.5 MiB | < 100 MiB | PASS |
| RSS profile | 20.9 MiB | 19.9 MiB | < 100 MiB | PASS |
| RSS generic | 29.3 MiB | 28.7 MiB | < 100 MiB | PASS |
| `get` p95 (n=30) | 12.36 ms (mean 11.87, median 11.82) | 13.15 ms (mean 12.17) | — (none set) | measured |
| Binary unstripped | 42,686,784 bytes (42.69 MB) | same | — | measured |
| Binary stripped | 41,187,056 bytes (41.19 MB) | same | — | measured |

### 5.4 Profiling before/after (the lazy-profile fix)

Spans (`RRG_TIMING=1`, source: `bench/bench-p4.md`) showed the
single biggest fixable cold-start cost was eager profile
loading: parsing 18 embedded TOML profiles + compiling every
declaration regex cost ~10 ms on every run, nearly half of a
~22 ms cold start, even for runs that never touch a profile.
Fix: `LazyProfiles` (`src/tier2.rs`, `OnceLock<ProfileSet>`) —
the set loads on first profile use only. Cold start: mean 25.97
→ 13.85 ms, p95 34.83 → 17.53 ms (target flipped FAIL → PASS);
`rrg get`: mean 22.66 → 12.17 ms, p95 29.70 → 13.15 ms.
Deliberate observable change: malformed-profile notices now
print on first profile use instead of at startup. Remaining
hotspots (measured, not fixed): `t1-parse` (tree-sitter C
parse, ~1,165 ms summed over the 503-file corpus run, ~54% of
tier time — library code); `t1-walk` (~447 ms summed, one `Vec`
allocation per tree node); `t3-finalize` (~52 ms summed).

## 6. Quality

Corpus (source: `eval/CORPUS.md`): 5 shallow-cloned repos
(go-task/task, BurntSushi/ripgrep, pallets/flask,
preactjs/preact, redis/redis; SHAs in `eval/CORPUS.md`) + 1
minified file — 3,018 files, 717,858 lines (raw count incl.
lockfiles/binary "lines"; code-only LOC is lower).

### 6.1 E1 — tier 2 / tier 3 vs tier 1 boundary agreement

Source: `results/e1-summary.md`, `results/e1-summary.csv`.
Tier 1 is pseudo-ground-truth, not truth. 809 of 986
candidates kept (all three tiers ran as forced); dropped files
are the hard cases — mostly `.h` (49), `.jsx`/`.tsx` (71
combined) and shell fragments (17/28) where tier 1 itself falls
back. Agreement numbers describe the files where all three
tiers run cleanly.

Micro-average, depth 1 (exact boundaries):

| Tier | Variant | P | R | F1 |
|---|---|---|---|---|
| profile | all | 0.7811 | 0.8247 | **0.8023** |
| profile | defs | 0.9290 | 0.8041 | **0.8621** |
| generic | all | 0.1611 | 0.5407 | 0.2482 |
| generic | defs | n/a (never emits defs) | 0.0 | n/a |

Depth 2: profile all F1 0.7892, defs 0.8216; generic all 0.1955.
Per-language, depth 1, profile vs generic (F1, all / defs):

| Lang | Files | Profile all | Profile defs | Generic all |
|---|---|---|---|---|
| c | 239 | 0.8089 | 0.8936 | 0.1830 |
| go | 160 | 0.8689 | 0.9840 | 0.3306 |
| javascript | 160 | 0.8361 | 0.8067 | 0.4889 |
| python | 117 | 0.8537 | 0.9505 | 0.1098 |
| ruby | 7 | 1.0000 | 1.0000 | 0.4250 |
| rust | 86 | 0.5551 | 0.5222 | 0.2716 |
| shell | 11 | 0.8255 | 0.5942 | 0.6757 |
| typescript | 29 | 0.7924 | 0.7985 | 0.3087 |

Hand-check: 49/50 tier-1 sections correct (98%); the one error
(#33, Rust `RegexMatcher`) is the bug fixed in P6 (§4, bug 12).
Caveat: E1 agreement numbers were measured with the pre-fix
binary; the fix moves a small number of tier-1 boundaries on
attribute-bearing files, so a re-run would shift a few rows
slightly, in the direction of the hand-check.

### 6.2 E2 — rrg vs universal-ctags 5.9.0

Source: `results/e2-summary.md`, `results/e2-summary.csv`.
60,529 tags over 3,018 corpus files (ctags rc=0); rrg outlined
2,986 files at full depth (auto tier).

| Direction | Value |
|---|---|
| ctags → rrg contained | 60,529/60,529 = **1.0000** |
| ctags → rrg name-matched | 31,097/60,529 = **0.5138** |
| rrg def sections with a matching ctags tag | 16,194/18,745 = **0.8639** |

Contained = 1.0 is near-vacuous (the partition invariant puts
every non-blank line inside some section); the discriminating
numbers are name-matched and rrg → ctags. Per language (shared
key; name-matched / rrg→ctags):

| Lang | ctags tags | Name-matched | rrg def sections | rrg→ctags |
|---|---|---|---|---|
| c | 11,547 | 0.7049 | 7,802 | 0.9991 |
| go | 2,383 | 0.7155 | 1,391 | 0.9993 |
| javascript | 2,318 | 0.4198 | 3,024 | 0.2493 |
| python | 2,466 | 0.8702 | 2,025 | 1.0000 |
| rust | 5,091 | 0.7484 | 3,794 | 0.9847 |
| typescript | 2,200 | 0.1518 | 453 | 0.5430 |
| ruby | 22 | 1.0000 | 20 | 1.0000 |
| shell | 140 | 0.8500 | 118 | 0.9492 |
| make | 290 | 0.7897 | 118 | 0.9831 |

JS/TS outliers are largely ctags 5.9.0 gaps (synthetic
`AnonymousFunction<hash>` names, 55 null-tag warnings, all in
preact JS/JSX; no `.d.ts` interface/getter tags), not rrg
misses — spot-checks show real rrg definitions ctags does not
tag. `cpp` shows 0 rrg def sections because the tools disagree
on headers (ctags calls redis `.h` C++, rrg calls them C; those
sections sit in the `c` row). JSON alone contributes 24,955 tags
(41% of all tags) — ctags tags every JSON key; rrg treats JSON
as generic text.

### 6.3 E3 — coverage statistics (whole corpus, auto tier)

Source: `results/e3-summary.md`, `results/e3-summary.csv`.
2,986 files, 713,299 lines (623,144 non-blank), 152,111
sections. Pooled synthetic-gap share **0.0058** (3,623/623,144
non-blank lines in synthetic gap sections); pooled error-region
share **0.0021** (1,530/713,299); pooled median section length
3 lines; max 2,243 lines.

Per language (gap share / depth-1 filler share — the broader
number: non-blank lines in top-level non-definition sections):

| Lang | Files | Sections | Gap share | Filler share | Err share |
|---|---|---|---|---|---|
| c | 288 | 12,296 | 0.0152 | 0.1082 | 0.0037 |
| go | 165 | 1,916 | 0.0005 | 0.0536 | 0.0161 |
| javascript | 215 | 8,626 | 0.0002 | 0.4906 | 0.0006 |
| python | 134 | 2,419 | 0.0022 | 0.0470 | 0.0000 |
| rust | 105 | 6,201 | 0.0000 | 0.1713 | 0.0000 |
| ruby | 10 | 83 | 0.0498 | 0.3473 | 0.0000 |
| shell | 43 | 808 | 0.0000 | 0.6280 | 0.0046 |
| typescript | 60 | 1,065 | 0.0000 | 0.3841 | 0.0079 |
| make | 9 | 310 | 0.0145 | 0.6581 | 0.0000 |
| data langs (css/html/json/yaml/…) | — | — | 0.0000 | 1.0000 | 0.0000 |

The gap share is small even where the filler share is large:
most inter-definition code lands in non-synthetic `code`
leaves, not in synthetic gaps. Data languages have filler 1.0
by construction (no definitions emitted).

### 6.4 E4 — self-containment (fetched sections re-parsed standalone)

Source: `results/e4-summary.md`, `results/e4-summary.csv`.
28,496 sections fetched with `rrg get --raw` (508 `part k/n`
splits excluded as fragments by construction); `rrg get`
failures: 0. Clean = re-parse stayed on tier treesitter with
zero error-region lines.

| Class | Sections | Parse-checked | Clean | Clean share |
|---|---|---|---|---|
| all | 28,496 | 16,904 | 16,706 | **0.9883** |
| depth 1 | 23,214 | 12,740 | 12,628 | **0.9912** |
| depth 2+ | 5,282 | 4,164 | 4,078 | 0.9793 |
| definitions | 17,927 | 16,730 | 16,614 | **0.9931** |
| other | 10,569 | 174 | 92 | 0.5287 |

11,592 sections fell back on re-parse and were "not
parse-checked", not failures (mostly one-line comment/code
leaves with nothing to section). Depth 1 is the primary number;
depth 2+ is fragment re-parse, not section quality (a nested
method re-parsed outside its parent can fail grammatically,
e.g. `&self` outside an `impl`). Definition clean share by
language: c 0.9879, go 1.0000, javascript 0.9926, python 1.0000,
ruby 1.0000, rust 1.0000, shell 1.0000, typescript 0.9591.

### 6.5 E5 — token efficiency (outline tokens / file tokens, chars/4)

Source: `results/e5-summary.md`, `results/e5-summary.csv`.
2,794 files (directory-walk set; 192 hidden files E3/E2 see
but E5 does not), 6,613,786 file tokens. Overall ratios
(pooled): **depth 1 = 0.1669, depth 2 = 0.2836, depth 3 =
0.3517.**

Per language (ratio d1 / d2 / d3):

| Lang | Files | d1 | d2 | d3 |
|---|---|---|---|---|
| c | 288 | 0.121 | 0.125 | 0.125 |
| go | 165 | 0.233 | 0.235 | 0.235 |
| javascript | 215 | 0.347 | 0.394 | 0.406 |
| python | 134 | 0.107 | 0.199 | 0.207 |
| rust | 105 | 0.116 | 0.242 | 0.248 |
| typescript | 43 | 0.211 | 0.235 | 0.236 |
| ruby | 10 | 0.221 | 0.247 | 0.262 |
| shell | 42 | 0.220 | 0.272 | 0.299 |
| markdown | 166 | 0.063 | 0.254 | 0.628 |
| json | 513 | 0.083 | 0.116 | 0.263 |
| yaml | 290 | 0.483 | 1.034 | **1.220** |
| html | 21 | 0.775 | 1.150 | **1.295** |
| css | 10 | 0.483 | 0.906 | **1.025** |
| sql | 2 | 0.744 | **1.072** | **1.072** |

Ratios above 1.0 are real: for data files the generic tier
emits one outline line per key/line, and each outline line is
padded to 46 columns — so a deep outline of a short-line data
file is longer than the file. The outline only saves tokens on
code; on data files it costs tokens.

### 6.6 E6 — end-task test (mock BM25 + real 0.5B LLM)

Source: `results/e6-summary.md`, `results/e6-summary-mock.md`,
`results/e6-llm-summary.md`, traces in `results/e6-traces/`.
42 queries (10 dev / 32 test; 29 "where", 13 "how") in
`eval/e6-queries.json`; candidate set per query = GT file + 9
same-language distractors from the same repo (10 files,
depth-2 outline). Mock selector: BM25 (k1=1.2, b=0.75,
camelCase splitting) over outline lines. Tokens are chars/4
unless noted.

Mock BM25 vs baselines:

| Split | Method | hit@1 | hit@3 | hit@5 | Mean tokens read |
|---|---|---|---|---|---|
| test (n=32) | outline | 0.594 | 0.750 | 0.844 | 12,920 |
| test | ctags | 0.719 | 0.844 | 0.875 | 5,653 |
| test | first50 | 0.031 | 0.031 | 0.031 | 3,637 |
| test | whole file | 1.000 | 1.000 | 1.000 | 69,608 |
| all (n=42) | outline | 0.571 | 0.738 | 0.810 | 12,440 |
| all | ctags | 0.690 | 0.833 | 0.881 | 5,124 |
| all | first50 | 0.048 | 0.048 | 0.048 | 3,494 |
| all | whole file | 1.000 | 1.000 | 1.000 | 62,045 |

Whole-file hit@k = 1.0 by construction (ceiling); its row shows
the token cost the outline avoids (~5× the outline on test).
By type on test: "where" — outline h@1 0.727 / h@5 0.864 vs
ctags 0.864 / 0.955; "how" — outline h@1 0.300 / h@5 0.800 vs
ctags 0.400 / 0.700. The outline beats ctags only at how-h@5.
Outline misses on test: e6-12, e6-19, e6-21, e6-24, e6-28.

Per-language, mock outline (recomputed in P6 from
`results/e6-traces/*.json` + `eval/e6-queries.json`; totals
reproduce the published 0.571 / 0.810 exactly):

| GT language | n | hit@1 | hit@5 |
|---|---|---|---|
| c | 16 | 0.688 | 0.875 |
| go | 6 | 0.833 | 1.000 |
| js | 3 | 0.667 | 1.000 |
| jsx | 1 | 0.000 | 0.000 |
| py | 8 | 0.500 | 0.750 |
| rs | 8 | 0.250 | 0.625 |

Rust is the weakest mock language (0.25/0.625 on n=8) — the
same language whose profile is weakest in E1.

Real LLM leg (Qwen2.5-Coder-0.5B-Instruct, llama-server
`-c 8192 -t 2`, temperature 0, max 96 completion tokens;
5-file candidate set, depth 2, file order shuffled, seed 7;
prompt-token cap 6,800 real tokens via `/tokenize`):

| Run | n | LLM h@1 | LLM h@3 | LLM h@5 | Mock (same 5-file sets) h@1 | h@5 | Excluded |
|---|---|---|---|---|---|---|---|
| dev, variant C (grammar) | 6 | 0.000 | 0.000 | 0.000 | 0.667 | 0.667 | 4 |
| test, variant C (grammar) | 14 | 0.000 | 0.000 | 0.000 | 0.500 | 0.786 | 18 |
| dev, variant C, no-comment | 7 | 0.000 | 0.000 | 0.000 | 0.571 | 0.714 | 3 |

**The 0.5B model scores 0/20 unique included queries at every
k.** On every query it returns the first file's first sections
in order, whatever the question — pure position bias, no
relevance ranking; the no-comment contrast changes nothing.
Variant A (free-form JSON) failed on dev 5/5 (enumeration +
basename truncation + token-cap truncation); variant B
(one-shot) was not run — the failure was structural, not
wording. Variant C (GBNF grammar over candidate ids): 27/27
parses valid, 0 dropped ids. Second finding: 18/32 test queries
(56%) exceed the 6,800-real-token cap as 5-file depth-2
outlines — that candidate-set size does not fit an 8k-context
0.5B model.

### 6.7 E7 — ablations (mock BM25 selector, 42 queries)

Source: `results/e7-summary.md`, `results/e7-summary.csv`.
Deltas vs the `auto` baseline. No-filler / no-comment /
name-only are outline-content ablations (no CLI flag exists);
tiers, no-merge, no-split use real CLI flags.

| Condition | hit@1 | hit@3 | hit@5 | Δh@1 | Δh@5 | Mean tokens |
|---|---|---|---|---|---|---|
| auto (baseline) | 0.571 | 0.738 | 0.810 | +0.000 | +0.000 | 12,380 |
| treesitter | 0.571 | 0.738 | 0.810 | +0.000 | +0.000 | 12,380 |
| profile | 0.500 | 0.690 | 0.738 | −0.071 | −0.072 | 12,646 |
| generic | 0.214 | 0.357 | 0.381 | −0.357 | −0.429 | 46,807 |
| no-merge | 0.571 | 0.738 | 0.810 | +0.000 | +0.000 | 12,391 |
| no-split | 0.571 | 0.738 | 0.833 | +0.000 | +0.023 | 12,189 |
| no-filler | 0.571 | 0.810 | 0.905 | +0.000 | +0.095 | 8,540 |
| no-comment | 0.690 | 0.762 | 0.810 | **+0.119** | +0.000 | 9,924 |
| name-only | 0.381 | 0.524 | 0.667 | **−0.190** | −0.143 | 9,853 |

Tier mix actually used (file counts): auto/treesitter —
generic 49, profile 5, treesitter 280; profile — generic 49,
profile 285; generic — generic 334. Mean tokens here is BM25
doc-text size (chars/4), not the rendered outline size from
E6 — use the deltas within this table, not across tables.

## 7. Where it breaks

Ranked findings, each with its evidence.

1. **A 0.5B model cannot select from outlines at all (E6
   LLM: 0/20).** The model returns the first file's first five
   sections on every query, with or without comments. This is
   the single most consequential finding: the outline pipeline
   is ready, but the intended consumer — a small LM asked to
   rank sections from a prompt — is not, in this prompting
   setup. BM25 on the same outlines gets hit@1 0.50–0.67, so the
   signal is in the outline; the failure is the model's, not
   the outline's. Do not read 0/20 as an outline-quality score.
2. **The generic name+body rule does not cover enough
   constructs (E1, E7).** Generic tier F1 vs tier 1 is 0.25
   (depth 1, all sections) against profile's 0.80, and generic
   as a selector scores hit@1 0.214 vs auto's 0.571 (E7) while
   costing 3.8× the tokens (46,807 vs 12,380). The generic tier
   never emits definition kinds, so it cannot name anything.
   Wherever a grammar or profile exists, the generic tier is a
   large quality loss; it is a fallback, not a substitute.
3. **Tier 1 vs the heuristic tiers: profile is close, generic
   is far — except Rust.** Profile depth-1 defs F1: go 0.984,
   python 0.951, c 0.894, javascript 0.807, typescript 0.799,
   shell 0.594, **rust 0.522**. The Rust profile misses roughly
   half the definitions tier 1 finds (recall 0.499). E6 agrees:
   mock hit@1 on Rust queries is 0.250 (n=8), the worst
   language. Rust is the language where the heuristic tier most
   needs work; elsewhere the profile is a credible stand-in.
4. **Tier 1 itself falls back on the hard files (E1, E3).**
   177 of 986 E1 candidates were dropped because a forced tier
   did not actually run — mostly `.h` headers (49),
   `.jsx`/`.tsx` (71) and shell fragments (17/28), via the
   health check (`no-sections` / error share). Error-region
   shares are highest in go (0.0161), typescript (0.0079) and
   shell (0.0046). Headers and JSX are tier 1's weak spots.
5. **Signature descriptions help the selector; comments are
   mixed (E7).** Name-only drops hit@1 by 0.190 and hit@5 by
   0.143 — the description text beyond the name carries real
   signal, so stripping outlines to bare names would hurt.
   No-comment *improves* BM25 hit@1 by 0.119 (0.690 vs 0.571)
   at 20% fewer tokens — but the LLM no-comment contrast was
   null (0/7 either way), so the BM25 gain must not be read as
   "comments hurt LMs". The two selectors disagree; only a
   capable LM can settle it.
6. **Filler is large in JS, shell and C headers (E3).**
   Depth-1 filler share: shell 0.628, javascript 0.491,
   typescript 0.384, C headers ~0.5 (per E3 notes). Much
   inter-definition code is unlabelled `code` leaves. E7 shows
   dropping filler *helps* BM25 selection (hit@5 +0.095 at 31%
   fewer tokens) — the filler is mostly noise to a selector,
   though it is what makes the outline a complete map of the
   file rather than a bare symbol list.
7. **Names hidden inside merged runs (E2).** rrg merges runs of
   `#define`s / `export var`s into one section whose description
   shows only the first line, so a tag on a later line cannot
   name-match — part of why E2 name-matched is 0.5138 overall
   (C 0.7049, TS 0.1518). The content is not lost (containment
   is 1.0), but per-name addressability is.
8. **Data files: outlines cost tokens (E5).** Depth-3 ratios
   above 1.0 for yaml (1.22), html (1.29), css (1.02), sql
   (1.07 at depth 2). Outlining data files at depth is
   counterproductive for the token-saving goal.
9. **Candidate sets do not fit small contexts (E6).** 56% of
   test queries exceed 6,800 real tokens as 5-file depth-2
   outlines; chars/4 underestimates real tokens by up to ~2×
   on comment-heavy outlines. Any real deployment needs depth 1
   and/or fewer files, or a larger context.
10. **The one hand-check error, now fixed (P6).** E1 #33
    (doc comment + `#[derive]` orphaning) is fixed (§4, bug 12).
    Residuals of the same family: multi-line attributes are not
    handled, and single-line definitions (e.g. tuple structs)
    keep their doc comments as gap leaves by design under the
    single-line rule.

## 8. Recommendations

In priority order.

1. **Do not build a selection UX on a 0.5B LM ranking raw
   outlines.** Either use a larger/capable model, a BM25 (or
   other lexical) pre-filter with the LM re-ranking a short
   list, or a different prompting format. The 0/20 result is
   structural (position bias + enumeration), not a wording
   problem — one-shot prompting was correctly skipped as a
   fix, and the GBNF grammar only fixed parse validity.
2. **Shrink the candidate set before it reaches the model:**
   depth 1 and/or fewer files per query (E6: 56% of test
   queries overflow 8k context as 5-file depth-2 outlines).
   Re-measure E6 at depth 1 before concluding anything about
   outline usefulness at small scale.
3. **Fix the Rust profile first** (E1 defs F1 0.522, E6 mock
   Rust hit@1 0.250). It is the weakest heuristic tier by a
   wide margin; profile-tier Rust is where a user without a
   grammar would feel the loss most.
4. **Improve tier-1 coverage of headers and JSX/TSX** (E1's
   dropped 177 files) or route those files to the profile tier
   before generic. The `.h`/JSX health-check fallbacks are the
   largest tier-1 coverage hole.
5. **Consider a no-filler / definitions-only outline for
   selection prompts** (E7: hit@5 +0.095 at 31% fewer tokens),
   but validate it on a capable LM, not on BM25 alone — the
   no-comment result shows BM25 and LM preferences diverge.
6. **Keep comments in outlines for LM use.** The BM25
   no-comment gain (+0.119 hit@1) did not transfer to the LLM
   (null contrast); stripping comments to save tokens is
   unsupported by the LM evidence.
7. **Keep signature descriptions; never ship name-only
   outlines for selection** (E7: −0.190 hit@1). The description
   is where the selector's signal lives.
8. **Do not outline data files at depth 3 for token saving**
   (E5 ratios > 1.0 for yaml/html/css/sql). Depth 1, or skip
   outlining data files and serve them raw.
9. **Expose per-name addressability inside merged runs**
   (`#define` runs, `export var` runs) so later names are
   findable — this would lift E2 name-matching and plausibly
   selection on C/TS.
10. **Re-run E1 after the P6 fix** to refresh the agreement
    numbers (pre-fix binary), and record fuzz exec counts on
    the next bounded fuzz run. Both are cheap and close the
    two known staleness gaps in this report.

## 9. Limitations and threats to validity

- **Tier 1 as pseudo-ground-truth (E1).** Agreement measures
  "how close are tiers 2/3 to tier 1", not "how correct is tier
  1". The 50-section hand-check (49/50) is the only direct
  correctness evidence for tier 1, and it is small; one of its
  50 was wrong, and that error class (attribute orphaning) was
  fixed in P6 *after* E1 ran, so E1's numbers describe the
  pre-fix binary.
- **Corpus selection.** Five repos (go-task/task, ripgrep,
  flask, preact, redis) as shallow snapshots from 2026-11-30,
  plus one minified file. They were chosen to cover Go, Rust,
  Python, JS/TS/JSX, and macro-heavy C — but they are five
  popular, well-maintained projects. Results may not transfer
  to private, generated, or single-file codebases; lockfiles
  and test-data files inflate the raw LOC (717,858) and the
  `unknown`/yaml/json rows.
- **Small query set (42).** E6/E7 rest on 42 queries (10 dev /
  32 test; per-language n as small as 1 for jsx). Per-language
  differences (e.g. Rust 0.250 vs Go 0.833) are suggestive, not
  conclusive; no confidence intervals are claimed.
- **Mock vs real selector.** All ablation conclusions (E7) and
  most of E6 rest on BM25, a lexical ranker. BM25 and the real
  LLM demonstrably disagree (no-comment helps BM25, is null for
  the LLM), so E7 deltas are hypotheses about LM behaviour, not
  measurements of it.
- **The 0.5B model's position bias.** The LLM leg measures one
  model (Qwen2.5-Coder-0.5B-Instruct Q4_K_M), one prompting
  format, temperature 0, max 96 completion tokens, in an
  8,192-token context. A different model, a listwise prompt, or
  a larger context could behave differently; 0/20 is a finding
  about this setup, not about "small LMs" in general.
- **Shared-cell benchmarking noise.** All timings come from a
  1.5-core shared cell; the P5 contaminated cold-start run
  (p95 34.21 ms during a concurrent download) shows how large
  the noise can be. P4/P5 agreement within noise is the
  reproducibility claim, not any single number.
- **Reference-tool versions.** E2 compares against
  universal-ctags 5.9.0 (2021 build); newer ctags covers newer
  language features better, so the JS/TS gaps attributed to
  ctags may shrink with a newer reference. E6's token counts
  mix chars/4 estimates (mock) and real `/tokenize` counts
  (LLM leg); the two are not interchangeable.
- **Fuzz coverage.** The fuzz target exists and is bounded, but
  no exec counts were recorded in P4/P5 and no fuzz run was
  executed in P6; "never panics on input" rests on the proptest
  suites (1,000 + 256 + 256 + 256 cases) and the
  `catch_unwind` isolation, not on a recorded fuzz campaign.
- **What this report does not claim.** No dedicated-core
  scaling, no throughput target verdict, no claim that outlines
  help any LM other than the one tested, and no claim that the
  E1 agreement numbers would be identical if re-run after the
  P6 fix (see §6.1 caveat).

## Appendix A. Clean-checkout verification (P6)

Method: exact tracked tree at HEAD (`e414c49`, the P6 fix commit)
via `git archive HEAD | tar -x -C .tmp/clean-checkout`
(`~/workspace/rrg/.tmp/clean-checkout`, gitignored scratch;
no `target/`, no corpus, no tools). All commands run from that
copy with `export PATH="$HOME/.cargo/bin:$PATH"`.

| Command | Result |
|---|---|
| `cargo build --release` | OK, 2m 14s (real 2m 14.785s); 1 warning (unused `anyhow` dependency — pre-existing, P0 note) |
| `cargo test` | **140 passed, 0 failed** (97 unit + 38 CLI + 4 property + 1 snapshot), matching the main-tree run |
| `./target/release/rrg fixtures/rust/sample.rs` | OK; header hash `@62d350`, output identical to the README example |
| `./target/release/rrg get fixtures/python/sample.py 2` | OK; `--- fixtures/python/sample.py#2 L4-6 ---` with numbered lines |
| `hyperfine --warmup 3 --runs 10 './target/release/rrg bench/data/file1000.py'` | Cold-start smoke: mean 14.0 ms ± 1.2, min 12.7, max 15.7 ms — consistent with the P5 clean re-run (mean 12.95, p95 13.63 ms) |
| `./target/release/rrg src/ --stats` | OK, 0.081 s wall, 515 sections, tier=mixed |

Every command in README.md was verified by running it (or its
exact form with existing fixture files substituted for the
`a.py`/`file.py` placeholders) from the clean copy, and the
README was fixed where verification found staleness: status
P4 → P6, test count 139 → 140, clean release build ~9 s →
~2m 15s (incremental ~18 s), whole-corpus outline ~1.6 s →
~6 s (5.7–7.0 s over three P6 runs in the main tree), single
8,829-line C file ~30 ms → ~100 ms, `get --hash` example now
uses the real `fixtures/python/sample.py` hash (`fa68f6`), and
`timing.rs` added to the layout list. The corrected corpus /
single-file figures are consistent with the P4/P5 bench data
(503 files / 102,765 lines in ~0.6–0.9 s scales to ~6 s for
2,794 files / 717k lines); the old figures were stale, not a
regression — no code changed between the P5 benchmarks and P6
except the P6 attribute fix, which touches only comment
attachment.

## Appendix B. Reproducing this report

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo test            # 140 tests (see §4)
cargo build --release
python3 bench/measure.py   # full benchmark re-run (hyperfine; see bench/bench-p5.md)
```

Evaluation scripts live under `eval/` (`e1.py` … `e7.py`,
`e6_llm.py`); their outputs are committed under `results/`.
The corpus (`eval/corpus/`) and model weights
(`eval/models/`) are gitignored and are not part of a clean
checkout — E1–E7 cannot be re-run from the checkout alone
without re-cloning the corpus (see `eval/CORPUS.md`) and
re-fetching the model (see `eval/TOOLING.md`).

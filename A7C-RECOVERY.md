# A7C Recovery Record — the gev-ai crate exists (pure relocation)

**Stage:** A7c of the A7 extraction (plan: `~/workspace/rrg-a7-plan.md`
§2/§5/§8, as approved with R1–R4). Baseline: `windows-w5-verify` @
`0997f24` (A7b accepted; all Windows tests passed, including the
corrected host proof). A7c creates the standalone `gev-ai` package and
relocates `ai_engine` into it behind a temporary re-export shim. It is
a mechanical checkpoint: no provider-resolution consolidation (A7e),
no UI change, no behaviour change of any kind. `manage` and `aistate`
do NOT move yet — that is A7d, where the shim also comes off. The A6h
host proof does not move yet either (A7d). **A7d not begun.**

## What landed

Two commits over the baseline:

1. **The crate + the move.** New standalone package `gev-ai` in `ai/`
   (lib `gev_ai`), following the repo's rrg/gev pattern — no
   workspace. `tui/src/ai_engine/**` moved with `git mv`:
   `mod.rs` → `ai/src/lib.rs`; `ailog.rs`, `client.rs`, `context.rs`,
   `gevcard.rs`, `paths.rs`, `persist.rs`, `retrieval.rs`,
   `session.rs`, `spanwrite.rs` → `ai/src/`; `gevcard/{keyring,
   policy, test_support, winacl}.rs` → `ai/src/gevcard/`. Content
   unchanged: the modules reference each other exclusively through
   `super::`-relative paths, which the flattening preserves exactly
   (a top-level module's `super` is the crate root, which holds the
   same module set). gev path-depends on gev-ai and re-exports it —
   `pub use gev_ai as ai_engine;` in `tui/src/lib.rs` — so **no gev
   call site changed**; gev's `test-support` feature now forwards to
   `gev-ai/test-support` (the feature and the dev-dependency
   self-reference moved with gevcard, per plan §2.3). The four engine
   integration suites moved to `ai/tests/` (`ai_client` 6,
   `ai_real_provider` 2, `ai_session` 5, `ai_stored` 3 = 16); their
   `gev::ai` facade imports were re-pointed at the owning `gev_ai`
   modules (`client` / `context` / `retrieval` / `session` /
   `gevcard` / `ailog`) — import plumbing only, no assertion touched.
   `ai/.gitignore` (`/target/`) added, mirroring `tui/.gitignore`.
2. **The plumbing adjustments** (below — the complete list).

## Dependency versions and features (R4)

gev-ai's manifest takes the moved modules' dependencies at gev's
exact pins and features, inherited unchanged: serde `=1.0.229`
(derive), serde_json `=1.0.154`, toml `=1.2.3`, ureq `=3.1.4`
(rustls, json), keyring `=4.2.0`, keyring-core `=1.1.0`, and
windows-sys `=0.61.2` target-gated to `cfg(windows)` with gev's
feature set (winacl only). No new dependency, no version bump, no
feature change anywhere. Verified against the lockfiles: the only
version line added to `tui/Cargo.lock` is gev-ai's own `0.1.0`; no
existing package's version moved. gev's manifest loses nothing at
this checkpoint (it still names the deps its remaining modules use).

## Non-verbatim adjustments — the complete list

The move is textual except for exactly these, each forced by the
crate boundary and each recorded in its commit:

1. **Child-process test-path strings (6).** The engine's
   multi-process tests spawn `current_exe --exact <test path>` with
   paths built from hard-coded `ai_engine::…` prefixes. In gev-ai the
   tests live at `client::tests::…` etc., so the six strings were
   re-pointed: `CLIENT_TEST_PREFIX` (client.rs), `TEST_PREFIX`
   (persist.rs), `TEST_PREFIX` (gevcard.rs), the e4 redirect child
   name (client.rs), the `nobody_store_child` name (gevcard.rs), and
   the keyring native-smoke child name (gevcard/keyring.rs). Without
   this the children match no test: 11 multi-process tests failed in
   the standalone crate while passing through the shim — the failure
   was observed, diagnosed to these strings, and fixed by them alone.
2. **`client::AppendGate` / `client::append_gate`: `pub(crate)` →
   `pub`.** gev's `manage` (in gev until A7d) composes the append
   gate across the new boundary, which crate visibility cannot
   reach. The type, the gate, and its A6a-pinned behaviour are
   unchanged; the A6f-2 doc notes on both items were amended to
   record the widening.
3. **Session's test seam gate.** `install_request` / `seed_history`
   were `#[cfg(test)]`; they now compile under
   `#[cfg(any(test, feature = "test-support"))]` — the established
   gevcard pattern — because gev's panel suite stages its disconnect
   pins through the seam from across the boundary, reachable in gev's
   test builds through gev's `test-support` forwarding. A release
   build sees neither cfg; the seam is as absent there as before.
4. **The A7a source-boundary test's walk** (`tui/tests/ai_a7a.rs`,
   stays in gev) follows the engine tree to `../ai/src`. Its own
   comment always said the manifest would become the primary
   enforcement at A7c; the textual check stays green over the moved
   sources plus `manage.rs`.

Doc comments inside the moved files still say `ai_engine` and, in
three places, `` `crate::manage` `` — historical prose about the
boundary, left verbatim on purpose; none of it is a path the compiler
resolves. The former `mod.rs` charter is now the crate doc of
`gev_ai`, which is what plan §2.1 prescribed.

## Counts — conserved, decomposed

Measured at the baseline tip first (Linux): root 259; gev lib 780,
bin 7, integration 39 (ai_a7a 5, ai_client 6, ai_host_proof 5,
ai_real_provider 2, ai_session 5, ai_stored 3, golden 2, highlight 9,
state_cli 2); tui total 826; grand total 1085. The `ai_engine` share
of the lib was measured by test-list, not taken from the plan:
**210** (ailog 9, client 87, context 10, gevcard 64, persist 24,
spanwrite 16; paths/retrieval/session carry none in-module). The
plan's planning-time figure was 216; the measured 210 is the number
conservation is stated against, and the discrepancy is the plan's
count, not a loss in the move — the post-move totals below account
for every test.

After A7c (Linux, all passing):

| Package | lib | bin | integration | total |
|---|---:|---:|---:|---:|
| rrg (root) | 195 + 46 + 9 + 3 + 4 + 2 across its targets | — | — | **259** |
| gev | **570** | 7 | **23** (ai_a7a 5, ai_host_proof 5, golden 2, highlight 9, state_cli 2) | **600** |
| gev-ai | **210** | — | **16** (ai_client 6, ai_real_provider 2, ai_session 5, ai_stored 3) | **226** |
| **Grand total** | | | | **1085 = baseline 1085** |

gev-ai also builds and tests **independently** (`cargo test` inside
`ai/` alone: 210 + 16, green) — the checkpoint's defining property.
`cargo check --all-targets` is clean in both packages; warning sets
match the baseline exactly (gev lib 2 / lib-test 3, the same five
warnings by name; gev-ai: none). Goldens did not move and are
byte-untouched (they stay in gev: `tui/tests/golden*`).

**Expected Windows:** grand total **1082** (the established −3 lib
delta, Jojo-verified at A7a/A7b/A6h). All platform-gated tests live
in the moved engine (gev's remaining sources carry none), so the
delta lands in the gev-ai lib: expected gev-ai lib **207**, gev lib
570, gev bin 7, gev integration 23, gev-ai integration 16, root 259.
If the run splits the −3 differently, the per-crate numbers are read
off the run and this record corrected — the grand total is the bar.

## Closure and footprint — measured, R4 discipline

- **gev-ai dependency closure** (`cargo tree --prefix none`, ` (*)`
  stripped, `sort -u` — the plan §7 method): **134 unique entries
  including gev-ai itself → 133 external crates**, exactly the plan
  §7 probe baseline (zero delta). With `--edges normal` the figure
  is 130 incl. self / 129 external. The corrected R3 closure
  assertion — `grep -E '^(rrg|gev|ratatui|crossterm|syntect)
  |^tree-sitter($|-)'` (the trailing space is what keeps `gev-ai`
  itself from matching) — finds **no hits** in the resolved tree.
  gev's own tree is 250 unique all-edges (249 + gev-ai itself) /
  241 normal-edges — the extraction adds the crate to gev's tree; it
  removes nothing from it, as the plan said.
- **Release footprints** (same methods as §7/A7b): rrg
  **44,583,168 B — identical** to baseline (the package is
  untouched). gev **53,645,488 B** vs the A7b baseline 53,507,552 B
  = **+137,936 B (+0.26%)**, measured. This is a size *increase*
  from splitting one crate's compilation into two (separate
  codegen, generic instantiation at the boundary), reported as
  measured; per R4 it is stated plainly and not netted against the
  closure numbers — the closure win (a standalone host links 133
  external crates instead of gev's tree) is a property of the new
  crate, not a gev binary saving, and none is claimed.
- **AI PTY smoke: 67/67** against this tree's release gev (required:
  the panel now reaches the engine across a crate boundary; scratch
  + log in `~/workspace/a7c-smoke/`).

## Standing fixture discipline (Jojo's instruction, recorded)

Future HTTP test fixtures use **blocking** sockets like the reliable
fixtures — blocking listener/accept, blocking reads, dropped
connections counted and asserted, never a non-blocking listener with
swallowed read errors. The authority is
`A7B-WINDOWS-FAILURE-RECORD.md`. The same convention is now recorded
in `~/AGENTS.md` (workspace conventions) alongside this record.

## What A7c deliberately did not do

No consolidation of the resolution assembly (A7e); no call-site
migration off the shim and no `manage`/`aistate`/host-proof move
(A7d); no CI workflow change (the parked A7a patch and the
three-package workflow land at A7d, with the boundary check failing
if `cargo tree` itself fails — Jojo's correction, recorded at A7b);
no configuration, authentication, or gevcard behaviour change of any
kind. **Stopped for Jojo's review and Windows verification. A7d not
begun.**

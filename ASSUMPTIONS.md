# ASSUMPTIONS.md — rrg P0 (ambiguities resolved while building)

Every choice below was made unilaterally where the spec left room, so P1
can challenge it. Nothing here overrides the spec; where the spec is
explicit, the spec wins.

1. **Exact version pins, not ranges.** All dependencies are `=x.y.z` and
   Cargo.lock is committed, so a later build reproduces P0 exactly.
   Trade-off: bumps are manual. (DECISION.md records the rule.)
2. **Tree-sitter core is the latest (0.27.2), not the 0.25-era pairing
   the spec anticipated.** The spec warned grammar crates "frequently
   conflict with the core crate version" — 0.27.2 + tree-sitter-rust
   0.24.2 was verified to build and parse cleanly, so latest was kept.
3. **CLI parsing via clap derive.** The depth positional shorthand
   (`rrg path/to/file.rs 3`) is resolved after parsing, not by clap:
   the last path is treated as depth iff it parses as an unsigned int
   AND does not exist as a path. An explicit `-d/--depth` always wins
   and the shorthand arg then stays a path. Covered by unit tests in
   `src/cli.rs` (including a numeric directory name staying a path).
4. **`get` ids are parsed as strings** (`Vec<String>`) in the CLI struct;
   numeric validation and the "unknown id, valid range is ..." error land
   in P1 with the section lookup.
5. **P0 stubs exit 2 with a stderr message** ("not implemented yet (P1)")
   for both outline and `get`. This is deliberate: P0 proves the CLI
   parses and the grammar works; it does not fake output. `--help` and
   `--version` work fully.
6. **Section model fields are as specced**, with `hidden_descendants`
   computed at render time (serde-skipped), not stored by producers —
   producers cannot know the requested depth.
7. **Fixture scope.** `fixtures/rust/sample.rs` covers one `use`, one
   struct with doc comments, one `impl` with two methods, and `main`
   with a line comment — enough to assert the four node kinds P1 will
   map first. More fixtures arrive with P1's mapping.
8. **No LICENSE file yet.** The spec does not name one; left for the
   parent/Jo to decide (same open question as context-prep).
9. **Release `opt-level = 2`, not 3.** Build time on the 1.5-core cell
   vs. runtime gain; revisit with benchmarks.
10. **`anyhow` added** although not in the spec's expected-needs list
    (see DECISION.md) — uniform error plumbing for `main`/`run`.
11. **Pre-existing `eval/corpus/` directory left untouched.** It was
    already present (empty) when P0 started; P0 added nothing under it.
12. **`.gitignore` ignores `target/` only; Cargo.lock is committed.**
    (An early draft accidentally listed Cargo.lock as ignored; fixed
    before the first commit.)
13. **Unused-dependency warnings left as-is in P0** rather than silenced
    or trimmed — the crates are P1 foundation, and removing them would
    just re-add them next phase.

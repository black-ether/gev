# AGENTS.md — permanent instructions for agents working on this repository

These are standing project rules. They outrank any single task brief
where they conflict on the topics they cover. Historical records
(`docs/archive/`) are reference material — they explain *why* things
are the way they are, but they are not implementation instructions;
where an archived record and the current code disagree, the code and
the active docs (`docs/ARCHITECTURE.md`, `docs/ENGINEERING.md`) win.

Before starting work, read `docs/CURRENT.md` and the active specification
it names. Update `CURRENT.md` in each coherent implementation commit,
replacing obsolete status. Use Git history for earlier checkpoints.

## What this project is

Three executables from four standalone Cargo packages (no workspace):

- `rrg` (root package) — structural code-outline CLI (tree-sitter).
- `gev` (`cli/`, package `gev-cli`) — the lightweight AI terminal
  utility: ask questions, generate shell commands, manage providers.
  This is the primary product surface.
- `gev-editor` (`tui/`, package `gev`) — the full-screen terminal
  editor/viewer for rrg outlines, with the AI panel built in.
- `gev-ai` (`ai/`, package `gev-ai`) — the shared AI engine as a
  library. It is **strictly internal**: never publish it, never make
  another product depend on it, never give it a path dependency on
  `rrg` or the editor.

Read `docs/ARCHITECTURE.md` before changing anything structural.
Read `docs/ENGINEERING.md` before touching credentials, state
persistence, the AI send path, clipboard, or test fixtures — it
records invariants that were each bought with a real failure.

## Philosophy

- **Lightweight core first.** `gev` must stay small and fast: its
  dependency closure is gev-ai plus a minimal terminal dependency
  (crossterm, for masked key entry). Anything heavy belongs in
  `gev-editor` or `rrg`, never in `gev`.
- **Measured over speculative.** A simpler mechanism is replaced
  only when a measured number beats it. No speculative
  abstractions, no scaffolding for features that are not approved,
  no unrelated refactoring in a change.
- **No new dependencies without explicit justification.** Prefer
  the standard library and crates already in the tree. If a change
  needs a new crate, say why in the change description and expect
  it to be challenged.
- **The host, not the model, holds authority.** The model proposes
  text; the host validates, the user approves, the host writes.
  Never give model output a direct path to the filesystem, a shell,
  or a credential store.

## Dependency boundaries (enforced by CI)

- `gev-ai`'s resolved closure must never contain `rrg`, the editor
  package, any `ratatui`-family crate (facade, core, widgets,
  backends), syntect, crossterm, or any tree-sitter crate.
- `gev-cli`'s resolved closure must never contain `rrg`, the editor
  package, the `ratatui` facade, `ratatui-widgets`, syntect, or any
  tree-sitter crate. The named exceptions are crossterm (masked key
  entry) and, since Jojo's 2026-12-11 session-wall decision,
  `ratatui-core` and `ratatui-crossterm` — the split crates, so a
  future wall widget written against ratatui-core can render in
  both binaries; the facade and its stock-widget crate stay banned.
- `gev` reaches structural extraction only by running the `rrg`
  binary as a subprocess on a snapshot file — never by linking it.
- Process delegation is **argv-only, never through a shell**, and
  exit codes propagate exactly.

## Platform

- **Windows-first local development, Linux fully supported.** The
  primary developer works on Windows; CI runs `windows-latest`,
  `ubuntu-latest`, `macos-15` (Apple Silicon) and `macos-15-intel`
  and all four must be green.
- Windows target checks must use `--tests` / `--all-targets` — a
  lib-only check misses errors in test code.
- Before any manual verification pass: `git pull` and rebuild.
  Stale binaries in `target/release` have caused multiple false bug
  reports.

## Security and credential invariants (do not weaken)

- A **rejected selected provider blocks** the send. Never silently
  substitute another provider. The block lifts only via repair or
  an explicit provider selection.
- Credentials are bound to their endpoint's origin through the one
  shared `endpoint_origin` parser. Remote HTTP endpoints are
  refused (`InsecureDestination`); loopback is allowed; stored-auth
  requests follow no redirects.
- Plaintext credential storage requires the caller's explicit
  consent as a **required API parameter**. An unrecognised storage
  policy is an explicit error, never a silent downgrade.
- Failure classes stay distinct (absent / store-unavailable /
  denied / integrity / origin mismatch / insecure destination /
  rejected auth / network). **Only a genuinely absent credential
  may trigger a key prompt.**
- No silent migration of a provider's auth method, ever.
  Still-referenced credentials are never deleted; removals
  disclose the credential's fate.
- A send-time freshness check compares the resolved provider
  configuration at dispatch; any difference refuses before
  transmission and names the change. Do not bypass it, and do not
  "helpfully" re-resolve and continue.

Full rationale and enforcers: `docs/ENGINEERING.md`.

## CLI behaviour contracts

- `gev` is **stateless**: separate invocations share no
  conversation history.
- **Stdout carries the final answer only.** Progress, notes and
  errors go to stderr. Exit codes: 0 success, 1 failure, 2 usage
  error, 130 interrupted.
- Logging is **off by default**; only the leading `--log` flag
  turns it on.
- `gev "question"` is the only direct AI form. There is no
  `gev ask`, no `--` delimiter, and no `gev config` (use
  `gev model`). A path-like argument is a typo guard: usage error
  with the `gev open` hint, no override.
- `gev -c` **generates** a shell command; it never executes one.
- Piped stdin is document/context input — never prompt or
  credential input.

## Build and test conventions

- All packages share one target directory (repo-root
  `.cargo/config.toml`): a release build drops `gev`, `gev-editor`
  and `rrg` side by side in `target/release/`. Build each package
  from its own directory; there is no workspace.
- Test per package: `cargo test --all` in `.`, `ai/`, `cli/`,
  `tui/`. Report test counts **decomposed per package**, never as
  a bare aggregate; a lower Windows total than Linux is expected
  (platform-gated tests), not a failure.
- HTTP test fixtures use **blocking** sockets (blocking
  listener/accept/reads). Dropped fixture connections are counted
  and asserted, never silently swallowed. See
  `docs/ENGINEERING.md` for the Windows failure that made this a
  rule.
- Parallel test execution is the default; `--test-threads=1` is a
  diagnostic, not a fix.
- Golden/snapshot files change only when the rendered output they
  pin legitimately changes, and every changed golden is named in
  the change description.
- Production transport honours `HTTP_PROXY`/`HTTPS_PROXY`;
  stripping proxy variables is a tests-only measure.

### Remote verification

- Run affected tests locally before completing a group. Select
  additional verification according to the scope and risk of
  the change.
- When remote CI is required, submit it after pushing the
  relevant revision, then continue with any remaining
  documentation, task records, and close-out work while CI
  runs independently. Do not block an agent session solely to
  wait for remote checks, and do not repeatedly poll pending
  CI jobs.
- Record the CI run reference, the tested revision, and the
  verification status. Pending checks belong under
  "Not verified" until their results are available — pending
  is never reported as passed.
- The evaluator verifies remote results against the exact
  implementation revision. If checks remain pending, the
  evaluator performs the available independent review and
  defers the final verdict rather than waiting.
- Failed checks become correction work. Required checks must
  pass before acceptance, merge, or release.

## Where things live

- `MAP.md` — the repository map: overview, component
  navigation, and cross-component relationships. Update it in
  the same commit whenever a change alters the repo's shape.
- `docs/ARCHITECTURE.md` — how the current system is put together;
  read before structural work.
- `docs/ENGINEERING.md` — invariants and the failures behind them;
  read before touching the areas listed above.
- `docs/HANDOFF.md` — current baseline, known debt, and what is
  stable vs. likely to change.
- `docs/TECHNICAL.md` — the `rrg` CLI reference.
- `docs/tui/AI.md`, `docs/tui/THEME.md` — editor user guides.
- `docs/archive/` — completed checkpoint records and superseded
  plans. Consult for evidence and rationale; do not implement from
  them.

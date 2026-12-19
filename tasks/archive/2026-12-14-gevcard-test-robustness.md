# Credential-store (gevcard) test robustness — recorded concern

Agent: Ether (recording Jojo's direction at PG6 closure)
Started: 2026-12-14T15:41:44+08:00
Completed: unknown

Status: **recorded and deferred** — not begun, no
production or test changes made. This file exists so
the concern is not lost inside the PG6 record; it is
a future gevcard round's item, to be briefed
separately.

## The concern

Two gevcard concurrency tests in `ai/` assert an
unconditional success outcome against behaviour the
store is DESIGNED to produce under contention:

- `verification_holds_under_concurrent_disjoint_writes`
  — a churn thread `unwrap()`s a put result; under
  heavy parallel load the store can legitimately
  answer `Unavailable` (the fold for lock contention
  past the 2 s deadline, and for rename-over-open-file
  failure, whose Windows retry is only 8×10 ms while
  a competitor's pre-lock ACL assessment runs outside
  the lock). The test performs 10+10 serialized puts
  amid ~292 parallel tests and asserts every put
  returns `Committed`.
- `two_processes_store_disjoint_credentials`
  (gevcard.rs:1380) — when a child writer process
  fails, the assertion prints no exit status or
  stderr, so the child's exact failure mode is
  unrecoverable from a CI log. A test-diagnostics
  gap, independent of the assertion question.

No lost-update or content assertion has ever failed
in these tests; sibling concurrency tests pass in
the same suites. The question for the future round
is what the tests should assert instead (bounded
retry? `Committed`-or-`Unavailable` with a final
consistency check?) and what diagnostics the child
path should print — a test-semantics decision, not
a store-behaviour change.

## Evidence

- First observed occurrence: CI run 49214536521
  (PG6 head `9c22713`), attempt 1, job
  `test (windows-latest)`, failing in the gev-ai
  step before any CLI test ran.
- Hana's E2 evaluation of PG6 (in
  `tasks/archive/2026-12-13-pg6-daemon-lifecycle.md`)
  classified it: **pre-existing Windows
  intermittency, not PG6-related** — no causal path
  exists (`ad049ff..9c22713` touches only `cli/`,
  `scripts/`, `MAP.md` and task records; no `ai/`
  source, no `Cargo.lock` change; gev-ai does not
  link daemon code), identical ai code passed the
  Windows ai step at `332799a`, `b26f249` and
  PG3/PG4/PG5 heads, and a failed-log search across
  15 earlier failed/cancelled branch runs found no
  prior gevcard failure.
- CI run 49214536521 attempt 2 completed 12/12
  green at the same head, including
  `test (windows-latest)` — consistent with
  low-rate intermittency.
- A Linux repeat (30/30, evaluator-run) excludes a
  deterministic break and says nothing about
  Windows timing.

## Scope note

Recorded separately from PG6 at Jojo's direction
(2026-12-14): PG6 is accepted and closed; this
concern neither blocked it nor is fixed here.

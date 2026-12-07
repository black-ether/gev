# A7b — Windows ai_host_proof failure record

Status: narrow correction staged (test file only) on
`windows-w5-verify` / `wip/a7b-checkpoint` under the checkpoint
discipline. Awaiting Jojo's Windows re-run, which is the verdict.
A7c does not begin until Windows verification passes.

## The two observed failures (Jojo, Windows, at da0df50)

1. First run: the full `ai_host_proof` target failed (4 passed, 1 failed)
   with socket error 10053 during model discovery, around line 686 of
   `tui/tests/ai_host_proof.rs`. The isolated
   `second_host_drives_the_full_management_lifecycle` test passed.
2. Latest run: same target, failure at line 732 — the second (post-restart)
   authenticated conversation rendered an empty answer instead of
   "Alpha answers from the second host." Provider selection, model
   selection and stored-credential retrieval assertions had already passed.

## Root cause (fixture, not production)

The host-proof stub differed from the reliable `ai_client` / `ai_session` /
`ai_stored` fixtures in one decisive way: it used a **non-blocking listener**
polled in a loop, and its per-connection read loop treated any read error as
a silent `break`, after which the connection was abandoned with no response
and nothing recorded.

On Windows, an accepted socket inherits the listening socket's non-blocking
mode. The first read on an accepted connection can therefore return
`WouldBlock` before the request bytes arrive; the old loop swallowed that
error, never completed the request head, and dropped the connection. That
single mechanism explains both failures:

- During discovery, the dropped/reset connection surfaces at the client as
  socket error 10053.
- During the post-restart conversation, the request never reaches the stub,
  the session ends with no committed Final, and the old `converse` helper —
  which returned only the rendered text — surfaced that as an empty string
  at the call-site assert, with the actual session error discarded.

The isolated-pass / full-target-fail pattern is consistent with a timing
race on socket readiness, aggravated under parallel load. A second,
independent interference was also found and removed: two tests set guards on
the **same** decoy environment variable name, so in parallel runs one test's
guard could remove the other's precondition mid-flight. The no-fallback test
now uses its own variable name (`GEV_A6H_DECOY_KEY_NOFALLBACK`).

Honest limit: the Windows socket behaviour cannot be executed on this
Linux VM. The diagnosis rests on the code-level difference from the fixtures
that pass reliably on Windows, and on the mechanism explaining both failure
signatures. Jojo's Windows re-run decides whether it is confirmed.

## Emulation evidence (Linux, 2026-12-08)

The mechanism was demonstrated by emulation: with the stub's accepted
stream forced into non-blocking mode on Linux (a scratch edit, reverted
and never committed), the **unmodified** stub logic failed **7 of 20**
full-target runs under CPU load — always 4 passed / 1 failed, always the
lifecycle test — reproducing **both** of Jojo's signatures:

- `discovery answers: "request failed: io: Peer disconnected"` at the
  line-686 site (the Linux wording of the dropped connection whose
  Windows wording is 10053);
- `left: ""`, `right: "Alpha answers from the second host."` at a
  `converse` assert (in those runs the *first* chat lost the race
  instead of the second — the same timing luck Jojo's runs showed).

## Ruled out

- **Production HTTP code.** Both ureq call sites (discovery in
  `list_models_status`, chat in `run_stream`) build a **fresh
  `ureq::Agent` per request** — no connection pool, no cross-request
  reuse — so pooled-connection theories and any "the second host
  generation reuses a dead connection" theory are excluded: the
  post-restart conversation is a new `Session`, a new agent, a new
  connection; only the stub is shared, and the failures also occurred
  pre-restart (discovery). The same engine client passes reliably on
  Windows against the blocking scripted stubs in three other targets.
- **Response delivery / teardown shape.** `write_all` + `flush` +
  immediate stream drop, with `Content-Length` and
  `Connection: close`, is byte-for-byte the reliable fixtures' shape
  and cannot be the differentiator.
- **Shared environment / concurrency as the cause.** Audited: ports
  are ephemeral (bind `:0`); temp homes are unique per test (pid +
  nanoseconds); every test forces the file backend from its own
  `ai.toml`, so no keyring or global credential state is shared; the
  proxy scrub is a subtractive process-wide `Once` every test wants.
  The shared decoy variable (above) was the one real interference
  found; no assertion in either test is sensitive to it, so it is
  hardened, not convicted. Parallel load *exposes* the stub race; it
  does not cause it, and no serialisation was added.

## The correction (confined to `tui/tests/ai_host_proof.rs`)

- The stub listener is blocking and accepted streams use blocking reads,
  matching the reliable fixtures. Shutdown uses a throwaway wake-up
  connection so the blocking accept can observe the stop flag.
- A connection that dies before a complete request is read, or whose
  response cannot be written, is **counted** (`Stub::dropped`) instead of
  silently swallowed; the lifecycle test asserts the count is zero for both
  host generations, so a recurrence is named as a stub failure.
- `converse` now asserts, at the point of the turn, that a committed Final
  answer exists, and on failure reports the session's own outcomes (notices
  carry the session error text) instead of returning an empty render.
- The no-fallback test uses its own decoy env variable name (above).

No production code changed. No blind retries. Parallel execution is
unchanged (no serialisation added). The Authorization-header and
Final-answer assertions are at full strength — the diagnostics assert
fires earlier and says more, it does not weaken anything.

## Linux verification of the correction (this VM)

- `cargo test --test ai_host_proof`: **10 consecutive full-target
  runs, 5/5 passed each**, run under the same CPU load that produced
  7/20 failures in the emulation.
- Full tui suite (`cargo test --all-targets`): lib **780/780**, bin
  **7/7**, integration **39/39** (ai_host_proof 5/5 within it) —
  totals unchanged at **826**, matching the A7b staged counts; root
  suite **259/259**. No test added or removed, and the warning set is
  unchanged (no warning originates from the edited file). Expected
  Windows total remains **823** (lib 777, bin 7, integration 39).

## What Jojo's re-run must show

On Windows at the staged tip: run the full `ai_host_proof` target
**as a target** (not only the isolated test), ideally a few
consecutive runs, plus the full tui suite. Pass = 5/5 in the target
every run and tui total 823. Only that pass closes A7b verification
and unblocks A7c. If the flake recurs, the failure now names itself:
either the lifecycle test fails on `the stub dropped no connection …`
(stub side, counted) or `converse` panics with the session's own
`error — …` notice (client side, verbatim) — either message is the
starting point for the next investigation, and neither can
masquerade as an unexplained empty answer.

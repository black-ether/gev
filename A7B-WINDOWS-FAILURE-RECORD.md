# A7b — Windows ai_host_proof failure record

Status: narrow correction prepared in the working tree (test file only,
uncommitted). Awaiting staging under the checkpoint discipline and Jojo's
Windows re-run, which is the verdict. A7c does not begin until Windows
verification passes.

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

Honest limit: the Windows socket behaviour cannot be reproduced on this
Linux VM. The diagnosis rests on the code-level difference from the fixtures
that pass reliably on Windows, and on the mechanism explaining both failure
signatures. Jojo's Windows re-run decides whether it is confirmed.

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

## Linux verification of the prepared correction (this VM)

- `cargo test --test ai_host_proof`: **10 consecutive runs, 5/5 passed
  each**, no flakes.
- Full tui suite: lib **780/780**, bin **7/7**, integration **39/39**
  (ai_host_proof 5/5 within it) — totals unchanged at 826, matching the
  A7b staged counts. Expected Windows total remains 823.

## Still outstanding

- Stage the correction (this record + the test-file change) on
  `windows-w5-verify` / `wip/a7b-checkpoint` under the checkpoint discipline.
- Jojo's Windows run of the full `ai_host_proof` target at the staged
  revision. Only that pass closes A7b verification and unblocks A7c.

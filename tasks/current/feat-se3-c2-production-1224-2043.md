# SE3-C2 production embedded CLI

- Agent: Codex
- Started: 2026-12-24 20:43:19 +08:00 (first explicit clock read, after initial Flowork discovery)

## Original prompt

Implement SE3-C2. Follow Flowork.

C1 local implementation checkpoint is accepted.

Continue on `feat/se3-c-embedded-cli` from the current C1 closeout. Verify ancestry of production revision `c71390ec96243755cfffffb37c7da06f2728a15c` and fixture correction `26fae67dfdd1c1de8e1c5101f51d8a7664ce6a81`.

Use the amended `docs/SE3-C-IMPLEMENTATION-PLAN.md`, Step 2 and development gates. Consult the accepted A/B/D contracts and C1 launch audit as necessary.

Complete the production embedded CLI attachment:

- Reuse EmbeddedOwner, the existing Session driver and B3 finish.
- Connect the actual production route for explicitly enabled, eligible SHELL invocations.
- Preserve C1 eligibility restrictions and final freshness checks.
- Implement physical Ctrl+C handling, cancellation and retirement.
- Implement cumulative non-execution timeout accounting across same-poll redispatch.
- Preserve authoritative custody, answer delivery and exit-status precedence.
- Integrate existing D recording and bounded diagnostics.
- Preserve live observation boundaries without implementing a renderer.

SHELL remains disabled by default. No approval cards. Enabled-but-ineligible invocations must report a bounded reason and remain executor-free.

Exercise the actual production CLI executable using controlled local provider fixtures and native command execution. Do not defer production attachment to E.

Include exact configuration and invocation instructions for owner manual testing in the closeout.

Run affected tests before required native regressions. Preserve existing acceptance criteria and report exact revisions, failures, reruns and limitations.

Do not wait for outstanding CI, modify gevh, expand credential backend support or begin unrelated refactoring.

Archive, commit and push. Stop at the C2 completion gate for consolidated independent C evaluation.

## Requirements

- [ ] Verify C1 ancestry and preserve admission, freshness and executor-free routes.
- [ ] Attach eligible production CLI invocations through EmbeddedOwner, Session and B3 finish.
- [ ] Verify physical interruption, retirement, cumulative timeout, delivery, status and D recording.
- [ ] Exercise the production executable and run affected tests followed by native regressions.
- [ ] Record owner reproduction, revisions and limitations. Archive, commit and push to the C2 gate.

## Baseline and composition checkpoint

`a89909004a54359f537ed093559cdcf3b0ee87b2` was checked out on `feat/se3-c-embedded-cli` with a clean tree. Both requested full C1 SHAs passed `git merge-base --is-ancestor`. Normal locked release CLI builds at this baseline measured 9,920,512 bytes on Windows and 13,850,224 bytes on Debian WSL. The existing modified WSL checkout was preserved. Native C2 builds use a detached ext4 worktree.

Before production routing, Windows `cargo test --locked --manifest-path cli/Cargo.toml --bin gev --test se3_embedded --no-fail-fast` passed 190 CLI unit tests and 22 owner tests. The first focused composition run executed both native command and redispatch, then failed because the new fixture expected a D shutdown warning row from a clean run. The corrected fixture checks the accepted clean-close behavior and the focused rerun passed.

The first Windows production `cli_ask production_` run sent malformed SSE because the previous one-line stub escaped quotes and backslashes only. The fixture now serializes SSE data as JSON. Both focused production tests passed on rerun. The subsequent affected Windows run included the `gev` unit target, `se3_embedded`, `cli_ask` and `cli_delegate`. Focused reruns passed handler restoration, both capability edit directions and credential-exclusion edits at the final gate.

# SE3-D3 embedded recording

Agent: Codex
Started: 2026-12-24T15:17:20.9093723+08:00

## Original prompt

Implement SE3-D3. Follow Flowork.

Continue on `feat/se3-d-recording` from D2 closeout `c8f9922`, with tested implementation `712e9169b66b670b7ff1914542bbb6639fe44c77`.

Use `docs/SE3-D-IMPLEMENTATION-PLAN.md` as the primary plan. Read Decision and scope, D3, Cross-repository compatibility contract, and the D3 completion and release gate. Consult D1/D2 interfaces and B3 contracts as necessary.

Complete D3 only:

- Resolve embedded logging intent, defaults, destination precedence and explicit overrides.
- Integrate asynchronous recording into embedded asks and generation-only invocations.
- Connect real recording bootstrap and closure to the private B3 composition.
- Project structured shutdown evidence from authoritative B3 health.
- Enforce the shared 100 ms final acknowledgement window.
- Complete policy, compatibility, failure-isolation and native regression verification.

Preserve accepted A/B ownership invariants, D1 storage bounds, D2 evidence semantics, live observation independence and existing daemon/editor behavior.

Repeat the full Windows editor suite and the three Linux component-update tests excluded from D1's final verification. Retain unexplained intermittent failures as explicit observations.

Update affected help and configuration documentation as specified by the plan.

Do not begin C, enable production SHELL, modify gevh or introduce another logging framework.

Run affected tests before broad verification. Archive, commit and push. Stop at the D3 completion gate for independent consolidated D evaluation. Do not merge or dispatch full candidate CI.

## Checklist

- [ ] Embedded intent, destination policy, asynchronous attach and close, and docs
- [ ] Private B3 recording bootstrap, structured shutdown and shared deadline
- [ ] Policy, compatibility, isolation and native verification
- [ ] Archive, commit and push at the D3 gate

## Owner amendment

Owner amendment to SE3-D3 logging policy, effective immediately.

Default logging ON only when effective SHELL is enabled. NEED alone must not enable logging.

Resolve the default from the effective SHELL capability at initialization, not whether a command actually executes.

Generation-only `gev -c` remains OFF by default regardless of capabilities.

Preserve explicit logging overrides, destination precedence, deliberate disable behavior and existing daemon/editor semantics.

Update the governing SE3 master plan, D3 implementation plan, affected policy tests, help and configuration documentation accordingly.

This supersedes the previous NEED-or-SHELL default policy. Do not change NEED functionality, D1 storage infrastructure, D2 evidence semantics or execution authorization.

Continue the current D3 implementation with this amendment. No separate task or planning phase.

## Implementation checkpoint

- Entry clock sampled after the initial Flowork and branch read. Worktree started clean at c8f9922. The locked Windows x64 CLI release baseline measured 9,691,648 bytes.
- Applied the owner amendment to both plans. Embedded CLI now resolves effective SHELL before Session construction, bootstraps asynchronously after preset cancellation, rechecks freshness before send and cap retry, and seals after retirement. Daemon v8 and editor retain their existing paths.
- B3 projects the final Health rows through bounded lifecycle admission and shares the diagnostic and recording acknowledgement window.
- Windows affected run passed cli_ask (15), cli_command (11), cli_pipes (49) and se3_embedded (14). The binary target caught a stale help length assertion and concurrent real-writer bootstrap in the credential tests. Both passed focused reruns after corrections.

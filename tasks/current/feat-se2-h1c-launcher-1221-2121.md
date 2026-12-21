# feat: SE2-H1c embedded CLI migration and launch coverage

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-21 21:21:23 +0800
- Completed: TBD

## Report

TBD

## Requirements checklist

- [ ] Verify and report exact starting revision before implementation.
- [ ] Encoder correction regression coverage for zero, one and multiple backslashes before embedded quotes.
- [ ] Include defective case in launcher/transport differential test.
- [ ] Verify round-trip against independent native parsing reference.
- [ ] Confirm Git Bash and PowerShell production command-line shapes unchanged.
- [ ] Run targeted transport tests and commit encoder correction separately.
- [ ] Migrate extension dispatch in `cli/src/extensions.rs` to restricted launcher.
- [ ] Migrate rrg outline generation in `cli/src/document.rs` to restricted launcher.
- [ ] Preserve executable selection, path, argv, environment, cwd, stdio, concurrent draining and failure classification.
- [ ] Complete reachability audit of known production launch sites and dependency surfaces.
- [ ] Implement narrow launch-site detector and reviewed allowlist with deferred gates.
- [ ] Demonstrate detector detects intentionally introduced unreviewed launch site.
- [ ] Run targeted native Windows compatibility tests for both migrated callers.
- [ ] Run affected compilation, formatting and Git whitespace checks.
- [ ] Archive task record, commit and push checkpoint branch; stop at H1c awaiting review.

## Plan

1. Verify starting revision and read H1c context.
2. Add encoder regression cases and run targeted transport tests; commit correction separately.
3. Migrate extension dispatch and rrg outline callers to restricted launcher with compatibility tests.
4. Audit reachability and process boundaries for production launch sites.
5. Add `scripts/check-windows-launchers.py` detector, allowlist and positive control.
6. Run targeted native verification, compilation/format/whitespace checks, archive, commit and push.

## Original prompt

> # SE2-H1c — Embedded CLI Migration and Launch Coverage
>
> Repository: `C:\Users\ncode\scripts\gev`
>
> Branch: `feat/se2-host-safety`
>
> Starting revision: latest committed and pushed SE2-H1b-R1 checkpoint.
>
> Verify and report the exact starting SHA before implementation.
>
> H1a, H1b and H1b-R1 are accepted at the checkpoint level.
>
> ## Required context
>
> Read:
>
> - Repository workflow instructions.
> - `MAP.md`.
> - Accepted revised `SE2-H-IMPLEMENTATION-PLAN-PI.md`.
> "C:\Users\ncode\scripts\gev-docs\context\SE2-H-IMPLEMENTATION-PLAN-PI.md"
> - `tasks/archive/feat-se2-h1a-launcher-1221-2017.md`.
> - `tasks/archive/feat-se2-h1b-launcher-1221-2033.md`, including the R1 addendum.
> - H1b-R1 task record.
> - Existing launcher implementation and immediate CLI consumers.
>
> ## Preliminary checkpoint — Encoder correction
>
> Authorize only the confirmed quoting correction identified by H1b-R1.
>
> 1. Correct the backslash-before-embedded-quote branch in `ai/src/exec/windows/transport/encoding.rs`.
> 2. Correct the equivalent test-only helper in `ai/src/exec/windows/tests/support.rs`.
> (step1 and 2 already corrected by me manually, you could check)
> 3. Add regression cases covering zero, one and multiple backslashes before embedded quotes.
> 4. Include the defective case in the launcher/transport differential test.
> 5. Verify round-trip behavior against an independent native parsing reference.
> 6. Confirm existing Git Bash and PowerShell production command-line shapes remain unchanged.
>
> Run targeted transport tests.
>
> Commit this correction separately before beginning caller migration.
>
> No broader transport changes or refactoring.
>
> ## H1c.1 — Migrate immediate Windows callers
>
> Migrate:
>
> - Extension dispatch in `cli/src/extensions.rs`.
> - rrg outline generation in `cli/src/document.rs`.
>
> Use the accepted restricted Windows launcher.
>
> Preserve:
>
> - Existing executable selection and path semantics.
> - Exact argument boundaries.
> - Environment inheritance and replacement behavior.
> - Working directory.
> - Extension data-directory environment handling.
> - Extension inherited stdin/stdout/stderr.
> - rrg null stdin and separately captured stdout/stderr.
> - Concurrent output draining.
> - Exit-code propagation and existing failure classification.
>
> Do not change non-Windows behavior.
>
> Keep existing production console behavior. H2 owns the console policy decision.
>
> ## H1c.2 — Reachability audit
>
> Audit all known production process-launch sites and dependency launch surfaces.
>
> Determine whether each launch site is reachable within a process that will host the embedded shell executor.
>
> Include:
>
> - Extension dispatch.
> - rrg outline generation.
> - Daemon startup.
> - Editor Git worker.
> - Other discovered native or standard-library launch paths.
>
> Record concrete reachability evidence and process boundaries.
>
> A deferred site must have an explicit reason and future host-enablement gate.
>
> Do not defer a reachable unrestricted launcher merely because it belongs to another module or feature.
>
> If an unexpected reachable path requires a substantial interface expansion or changes another host's behavior, stop and report.
>
> ## H1c.3 — Launch-site regression detector
>
> Implement the narrow detector and reviewed allowlist required by the accepted plan.
>
> Requirements:
>
> - Identify new unreviewed first-party Windows launch sites.
> - Distinguish production, test-only, accepted native executor and restricted launcher paths.
> - Record deferred sites with their reachability justification and host gate.
> - Demonstrate that an intentionally introduced unreviewed launch site is detected.
>
> The detector is a regression tripwire, not proof of complete inheritance safety.
>
> Do not build a general static-analysis framework.
>
> ## Verification
>
> Run targeted native Windows compatibility tests for both migrated callers.
>
> Cover:
>
> - Executable-selection decoys.
> - Argument preservation.
> - Environment inheritance and clearing.
> - Working directory.
> - Extension stdio and exit status.
> - rrg stdout/stderr capture and failure behavior.
> - Restricted inheritance through the actual migrated caller paths.
> - Existing affected launcher and transport regression tests.
>
> Reuse H1b fixtures where appropriate. Do not repeat unrelated full suites.
>
> Run affected compilation checks, formatting and Git whitespace checks.
>
> ## Boundaries
>
> - No H2 production console flag changes.
> - No Unix launcher changes.
> - No editor or daemon attachment.
> - No speculative launcher expansion.
> - No custody or supervision redesign.
> - No new dependencies.
> - No full CI.
> - No merge into shell-execution.
>
> ## Workflow
>
> Initial active-run budget: 15–25 minutes, excluding compilation and native verification.
>
> Keep the encoder correction, caller migration and launch-coverage work as distinguishable commits on the same integration lineage.
>
> Stop at a coherent checkpoint if an architectural issue emerges.
>
> ## Closeout
>
> Create and archive the task record according to repository workflow requirements.
>
> Report:
>
> - Exact starting and resulting revisions.
> - Encoder correction and regression evidence.
> - Migrated caller behavior.
> - Complete launch-site inventory and reachability decisions.
> - Deferred sites and their host gates.
> - Detector positive-control evidence.
> - Exact test commands and results.
> - Remaining blockers.
> - Implementation and verification time.
>
> Commit and push the checkpoint branch.
>
> Stop at H1c awaiting review. Do not begin H2.

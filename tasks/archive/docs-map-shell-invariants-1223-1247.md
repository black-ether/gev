# docs — Split shell-execution detail between MAP.md and docs/ENGINEERING.md

- Agent: Pi
- Started: 2026-12-23 12:47:34 +0800 (CST)
- Completed: 2026-12-23 13:19:03 +0800 (CST)
- Baseline: `fix/se2h-powershell-utf8` at `d8c39fe25c5130405f8b6db82326138a63ba13c0`
- Branch/worktree: `docs/map-shell-invariants` at `../gev-docs-map-shell-invariants`

## Original prompt (verbatim)

Task: Split shell-execution detail between MAP.md and docs/ENGINEERING.md.

Follow Flowork.

Baseline:
fix/se2h-powershell-utf8 at d8c39fe25c5130405f8b6db82326138a63ba13c0

Create an isolated branch or worktree from that revision, for example:
docs/map-shell-invariants

Preserve the parent working tree at C:\Users\ncode\scripts\gev. Do not modify, stage, move, or discard:
- the existing MAP.md policy-amendment changes
- untracked docs/SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md

Read the parent MAP.md diff as an input to this task. Its policy amendments must be incorporated into the new MAP.md and ENGINEERING.md wording:
- explicit effective SHELL capability authorizes autonomous execution
- no per-command consent
- daemon and editor shell execution remain refused during SE3
- agentic NEED or SHELL invocations log by default
- ordinary Q&A and gev -c do not log by default
- explicit logging overrides remain supported
- obsolete approval-specific interfaces are to be removed during SE3

Problem:
The two shell-execution bullets in MAP.md currently occupy about 116 lines. MAP.md has become a mixture of repository orientation, accepted safety invariants, SE3 obligations, and evaluation closeout detail.

docs/ENGINEERING.md and docs/ARCHITECTURE.md currently contain almost none of the shell-execution detail. Most evidence lives in archived task records, while some current obligations exist only in MAP.md. Preserve every current decision and obligation during the split.

Required result:

1. MAP.md becomes an orientation document again.
   Keep the shell-execution material to roughly 25–35 lines covering:
   - executor exists under shared custody and no production host attaches it yet
   - SE2-H acceptance status and evaluated revision
   - Session dispatch identity and executor ownership at the current code level
   - shell capability defaults off
   - SE3 authorization policy, clearly marked as policy for SE3 rather than current implemented behaviour
   - Windows resource defaults
   - accepted Unix resource limitations
   - deferred Ctrl+Break and default-terminal compatibility testing
   - SE3 as the next host-enablement gate
   - links to the detailed ENGINEERING.md section, SE3-A plan, and relevant acceptance records

2. docs/ENGINEERING.md gains a dedicated shell-execution invariants section.
   Move the detailed current invariants and SE3 obligations there, organized under clear headings. Cover at least:
   - custody reservation, charges, retained ownership, recovery, and abandonment
   - Unix and Windows backend responsibilities
   - Windows registry anchoring and process-terminal shutdown
   - Windows commit measurement, admission, Job Object limits, page-granular readback, membership limits, and retained-lease limits
   - Unix lifecycle guarantees and accepted resource limitations
   - macOS descriptor-proof limits and fail-closed cases
   - test-support fault-hook isolation
   - deferred terminal compatibility testing
   - SE3 single-execution admission, including hidden and evicted charged rows
   - executor retention, bounded shutdown, unresolved-custody reporting, and exit-code precedence
   - launch-path coverage and deferred launch work
   - capability freshness, cancellation, daemon/editor refusal, and generation-only gev -c
   - recording, redaction, spill bound or compliant omission, quotas, disk degradation, platform tests, and real-provider smoke
   - mode-dependent logging defaults and explicit overrides

3. Preserve tense and authority accurately.
   - Current implemented behaviour must read as current behaviour.
   - SE3 policy and obligations must read as planned work.
   - Accepted limitations must not become stronger claims during rewriting.
   - Deferred work must remain deferred.
   - Do not reintroduce per-command approval as current or planned policy.

4. Avoid duplication.
   - MAP.md summarizes and links.
   - ENGINEERING.md carries detailed invariants.
   - Archived task records remain the evidence and history.
   - docs/SE3-A-IMPLEMENTATION-PLAN.md remains the detailed admission design.
   - Do not copy long evaluation narratives into ENGINEERING.md.

5. Include a preservation checklist in the Flowork task record.
   Map each major block removed from MAP.md to its new location in ENGINEERING.md, MAP.md summary form, SE3-A plan, or an existing archived record. Call out anything intentionally dropped as duplicated or obsolete, with the reason.

6. Verification:
   - report MAP.md line count before and after
   - report shell-execution line count before and after
   - check every new internal link and heading anchor
   - search MAP.md and docs/ENGINEERING.md for obsolete approval wording
   - run git diff --check
   - inspect the final diff for accidental policy changes

Constraints:
- Documentation only.
- No production code changes.
- No SE3 implementation.
- No host enablement.
- Do not edit docs/SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md in this task.
- Do not dispatch CI.
- Commit and push the documentation branch unmerged.

Deliverable:
Report the branch, exact head revision, files changed, before-and-after line counts, preservation-checklist location, verification results, and parent working-tree state.

## Correction prompt (verbatim)

Correction to docs/map-shell-invariants at 23fbf1b.

The MAP.md revision is rejected. MAP.md describes relationships
between modules at a high level. It must not retain module-specific
policy, defaults, limitations, acceptance detail, deferred testing,
logging rules, exit codes, or SE3 obligations.

Reduce the shell-execution entry to ownership and connection only:
gev-ai owns ShellExecutor and shared custody, Session may hold one
executor, platform backends sit behind that boundary, hosts attach
an executor explicitly, no production host attaches one yet, and
SE3 connects the embedded CLI host. Link to ENGINEERING.md for
detail.

Restore ai/src/ailog.rs to a simple module description. Keep the
detailed material in docs/ENGINEERING.md and update the preservation
checklist and task record. Documentation only, push unmerged, and
report the new head and MAP.md shell line count.

## Requirements checklist

- [x] Isolated branch/worktree from `d8c39fe`; parent working tree preserved.
- [x] Incorporate all parent MAP.md policy amendments into new MAP/ENGINEERING wording.
- [x] MAP.md shell material reduced to ~25–35 lines with required summary coverage and links.
- [x] docs/ENGINEERING.md dedicated shell-execution invariants section covers all required topics with accurate tense/authority.
- [x] No duplication; no reintroduced per-command approval; no accidental policy changes.
- [x] Preservation checklist mapping each removed MAP block to destination; dropped items justified.
- [x] Verification: line counts before/after, links/anchors, obsolete approval wording search, `git diff --check`, final diff review.
- [x] Documentation only; no SE3 implementation/host enablement/plan edit/CI dispatch.
- [x] Commit and push branch unmerged; report required deliverable details and parent working-tree state.

## Correction requirements checklist

- [x] MAP.md shell entry reduced to ownership and connection only; no module-specific policy, defaults, limitations, acceptance detail, deferred testing, logging rules, exit codes or SE3 obligations.
- [x] MAP.md shell entry covers gev-ai ownership of ShellExecutor and shared custody, Session's one-executor limit, platform backends behind the boundary, explicit host attachment, no production host attached yet, and SE3 connecting the embedded CLI host.
- [x] MAP.md links to ENGINEERING.md for detail.
- [x] `ai/src/ailog.rs` restored to simple module description (`research logging`).
- [x] Detailed material remains in `docs/ENGINEERING.md`; preservation checklist and task record updated.
- [x] Documentation only, committed and pushed unmerged; new head and MAP shell line count reported.

## Preservation checklist

Final state after the correction: `MAP.md` carries only the ownership and
connection summary for shell execution and links to `docs/ENGINEERING.md` for
detail. All detailed policy, defaults, limitations, acceptance status,
deferred testing, logging rules, exit codes and SE3 obligations remain in
`docs/ENGINEERING.md` (`## Shell execution invariants`), the SE3-A plan, or
the archived evidence records.

| Removed MAP.md block | Final location |
|---|---|
| SE2-H acceptance status, H-E3 evaluated revision `8142087`, later PowerShell UTF-8 correction, no host enablement | `ENGINEERING.md` shell intro; archived H-E1/H-E2/H-E3 records and PowerShell UTF-8 correction. MAP keeps only “no production host attaches one yet” and “SE3 connects the embedded CLI host”. |
| Session dispatch identity and single-executor ownership; `shell` capability defaults off; obsolete approval interfaces | MAP ownership/connection summary (Session may hold at most one executor; hosts attach explicitly; no production host yet; SE3 connects embedded CLI); `ENGINEERING.md` §Current executor ownership and custody and §SE3 capability policy. |
| Shared custody model: reservation before native acquisition, one charge through recovery/retention/abandonment, exceptional retained owners, visible retained ownership, recovery, explicit abandonment | MAP ownership summary (`gev-ai` owns `ShellExecutor` and shared custody; platform backends behind that boundary); `ENGINEERING.md` §Current executor ownership and custody; detailed SE3 admission design in `docs/SE3-A-IMPLEMENTATION-PLAN.md`. |
| Unix and Windows backend responsibilities and module layout | MAP ownership summary (platform backends sit behind the `gev-ai` boundary); `ENGINEERING.md` §Platform backends. |
| Windows registry anchoring, process-terminal shutdown, host lifecycle and Windows reverse-inheritance prerequisites | `ENGINEERING.md` §Platform backends/§Windows registry anchoring and §SE3 launch-path coverage. |
| Windows exact commit measurement/admission, owner-approved defaults, Job Object limits, page-granular readback, retained-lease limits, membership limits, hidden-console accounting, deferred configurable policy | `ENGINEERING.md` §Windows resource admission and Job Object limits; archived H4a/H4b/H4c records remain evidence. |
| Unix lifecycle/cancellation/timeout/descriptor/custody guarantees; accepted lack of process/memory/admission limits; deferred Unix resource protection | `ENGINEERING.md` §Unix lifecycle, accepted limitations and macOS proof. |
| macOS XNU `fd_nfiles` descriptor proof and fail-closed cases (65,536-slot cap, transient pipe shortage, interrupted bound read) | `ENGINEERING.md` §macOS descriptor proof and fail-closed cases; archived H-E2/H-E3 and C3 records remain evidence. |
| Test-support fault-hook isolation | `ENGINEERING.md` §Test-support fault-hook isolation. |
| Deferred physical Ctrl+Break and Console Host versus Windows Terminal compatibility testing | `ENGINEERING.md` §Deferred terminal compatibility testing. |
| SE3 single-execution admission including hidden/evicted charged rows, atomic with reservation, future concurrent-host aggregate policy | `ENGINEERING.md` §SE3 single-execution admission; detailed design in `docs/SE3-A-IMPLEMENTATION-PLAN.md`. |
| Executor retention, bounded shutdown, unresolved-custody exit 3 precedence, bounded reporting/blocking I/O, separate `Drained`/`Outstanding` tests | `ENGINEERING.md` §SE3 retention, shutdown and exit reporting; archived H-E2/H-E3 records remain evidence. |
| Launch-path coverage (`tput`, `unixexec`, dispatch/refusal sites) and all deferred launch work | `ENGINEERING.md` §SE3 launch-path coverage and deferred launch work; archived H-E2 record remains evidence. |
| SE1-F acceptance/capability freshness, cancellation/Ctrl+C, daemon/editor refusal, generation-only `gev -c`, approval-policy replacement and obsolete-interface removal | `ENGINEERING.md` §SE3 capability policy, freshness, logging and verification; archived SE1-F record remains evidence. |
| Mode-dependent logging defaults (agentic NEED/SHELL on; ordinary Q&A and `gev -c` off) and explicit overrides | `ENGINEERING.md` §SE3 logging defaults and overrides; parent MAP.md policy diff input and SE3-A plan policy preamble. MAP’s `ai/src/ailog.rs` line is restored to the simple module description `research logging`. |
| SE0 A7–A11 recording, redaction, 8 MiB spill bound or compliant omission, aggregate quotas, disk/slow-sink degradation, platform tests, real-provider smoke; artifact/spill/disk distinction from H4 admission | `ENGINEERING.md` §SE3 recording, redaction, spill and degradation. |

### Intentionally dropped or superseded

- The old MAP wording `Session owns approval`, `one-shot interactive approval`,
  `noninteractive refusal`, and `approval sites` is obsolete under the owner's
  policy amendments (explicit effective `SHELL` authorizes autonomous execution;
  no per-command consent; obsolete approval-specific interfaces are removed
  during SE3). It was not carried into current or planned policy; only the
  planned removal of obsolete interfaces is recorded in `ENGINEERING.md`.
- By the correction, MAP no longer carries shell policy, defaults, limitations,
  acceptance detail, deferred testing, logging rules, exit codes or SE3
  obligations, and no longer links directly to the SE3-A plan or acceptance
  records from the shell entry. All detail remains in `ENGINEERING.md`, the
  SE3-A plan and the archived records; MAP links to `ENGINEERING.md`.
- The parent MAP.md package-map policy amendment for `ai/src/ailog.rs` is not
  retained in MAP; the line is restored to the simple module description
  `research logging`, while the logging policy remains detailed in
  `ENGINEERING.md`.

## Verification

- MAP.md line count: baseline `330` -> final `231` (initial split at `23fbf1b` was `259`; correction reduced it to `231`).
- Shell-execution line count: baseline `106` lines -> final `7` lines (lines 176–182; initial split was `35`).
- `ai/src/ailog.rs` MAP line: `research logging` (no policy/default).
- Internal links/anchors: MAP shell entry links only to `docs/ENGINEERING.md#shell-execution-invariants`; heading anchor verified; all links in MAP/ENGINEERING exist.
- Obsolete approval wording search: no old approval-policy phrases (`Session owns approval`, `one-shot interactive approval`, `noninteractive refusal`, `approval sites`, `per-command approval`, `mandatory interactive-terminal`) remain; remaining hits in MAP/ENGINEERING are planned removal/negation or unrelated credential/owner approval text.
- `git diff --check`: clean.
- Final correction diff inspected: only `MAP.md` and this task record changed; `docs/ENGINEERING.md` is unchanged from `23fbf1b` and retains all detailed material; no production code, no SE3 implementation, no host enablement, no edit to `docs/SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md`, no CI dispatch.
- Parent working tree preserved at `C:\Users\ncode\scripts\gev`: still `feat/se2-host-safety` at `3c143e2`, with existing `M MAP.md` (diff SHA-256 `8ce770fa388730710c16509f51b90aa0a9154806933cb03509c63017993ad302`) and untracked `docs/SE3-EMBEDDED-HOST-IMPLEMENTATION-PLAN.md` untouched.

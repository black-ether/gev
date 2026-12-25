# Flowork — task management protocol

## 0. Enter

Follow the steps in chronological order. Apply requirements relevant to the assignment.

**First action:** capture the start time from the system clock, including UTC offset, before substantive file reads, investigation, planning or implementation.

The owner may override individual workflow requirements.

## 1. Prepare

### Record

Use one primary document per task. Do not create or modify other documentation unless explicitly requested by the owner. Keep plans, findings, verification evidence and reports in the primary task record or requested deliverable.

For implementation tasks, create:

`tasks/current/<type>-<name>-<MMDD-HHmm>.md`

Use a short type (`feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `ui`, etc.) and a 2–4 word name.

For design, investigation, audit, review, evaluation or experiment tasks, use the requested deliverable or report as the task record. If no destination is specified, use the task record naming convention above. Do not create a separate administrative record.

Initialize implementation task records before substantive work using this exact section order:

```markdown
Agent:
Start time:
End time:

- Outcome:

## Requirements checklist

## What changed

## How

## Verification

## Left over

## Original prompt
```

Fill Agent, Start time and the concise requirements checklist at initialization. Leave End time and Outcome empty until closure. Update existing fields and sections in place; do not append duplicate reports or timestamps. Keep this order throughout the task. Original prompt must remain the final section.

The owner supplies the original prompt and scope-changing follow-up prompts manually under Original prompt. Leave this section empty until supplied. Do not reproduce prompts, insert placeholders or edit owner-supplied text. Record requirements and scope changes in the checklist as applicable.

Owner-added prompts in the current task record are authorized task-record changes. Preserve them verbatim and include them in subsequent task commits, including the closing commit. Re-read the record before updating, archiving or committing it to preserve owner edits. This authorization does not extend to unrelated owner changes.

For document-led tasks, retain the requested deliverable structure, record Agent, Start time and End time at the top, and keep Original prompt as the final section. Do not create a separate administrative record.

### Readiness

Check prerequisites relevant to the assignment:

- Required references, repositories and revisions are accessible.
- Branch, HEAD and working tree state match the assignment.
- Required tools, platform and verification environment are available.
- Necessary write, commit and delivery capabilities are available and authorized.

Check actual capabilities where uncertainty exists.

If a required prerequisite is missing, stop before dependent work and report the blocker. Do not silently substitute references, environments or verification methods.

Distinguish pre-existing work from task-owned changes. Owner-authorized pre-existing documentation edits may be checkpointed in a separate commit.

### Baselines

Capture required before-state evidence before editing.

- New dependency or large feature: measure release binary size.
- Performance work: measure the relevant baseline.
- Bug fix: reproduce the defect and establish regression evidence.

Use comparable conditions for before-and-after measurements. Do not silently substitute historical measurements for missing baselines.

Consult relevant engineering invariants before changing the affected implementation.

### Resources

When scratch space is needed, use `../scratch/<repo>/<task-name>/`. Do not use shared build targets or caches as scratch storage.

## 2. Execute

Implement or investigate within the authorized scope.

Plan or log major steps only when needed for coordination, checkpointing or incremental commits. Do not maintain a running activity diary.

For implementation tasks, commit after each major functional edit passes local tests. Include the task record and use the wording of the corresponding plan step, log entry or checklist item.

For document-led tasks, work directly in the deliverable. No separate progress log or intermediate commits are required unless needed for coordination.

Commit task-owned changes without asking. Pushing and merging require authorization.

Investigations do not modify production code unless explicitly authorized.

## 3. Verify

- Verify affected paths and applicable requirements.
- Tick requirements only when implemented and verified.
- Account for required test targets, including those not run.
- Repeat applicable baseline measurements under comparable conditions.
- Follow relevant verification and CI invariants in `docs/ENGINEERING.md`.

If local verification cannot cover the risk, dispatch CI on a work branch when authorized.

Do not wait or poll. Record the tested revision and run link as CI pending in the task record.

Do not merge until required verification passes.

## 4. Close

### Resources

Preserve required deliverables and evidence.

Remove disposable task-owned scratch and temporary files. This cleanup is preauthorized.

Record the path, size and reason in the task record when retained task-owned artifacts exceed 100 MB in total.

Never clean shared targets, shared caches, another agent's files or pre-existing work without authorization.

Leave no unaccounted task-owned repository changes.

### Record and commit

Record verification evidence once.

Archive records created under `tasks/current/` to `tasks/archive/`. Deliverables with an explicitly requested destination remain there. put other types of paper work in `docs/<type>`,(evl, design, experiment etc.) create the folder is needed.

Fill End time in its existing position from the system clock, including UTC offset, immediately before the closing commit or final reply. Never append the completion timestamp at the end of the document.

Commit completed implementation changes and records, including owner-added prompts. Check the final working tree and ensure no task-record edits remain uncommitted. Document-led tasks use record-only commits when their deliverables belong in the repository.

### Report

Complete the existing task record with the outcome, changes, approach, verification evidence, failures, unverified work and decisions. Include required before-and-after measurements, final working tree state and ownership of remaining uncommitted changes. Keep the canonical implementation record fields in order. Mark inapplicable fields as N/A.

For document-led tasks, record these details in the requested deliverable as applicable. Do not create a second report.

### Final reply

Use a concise natural-language paragraph stating the outcome, what was accomplished, commit and push status, current branch, final commit hash and working tree state.

Follow it with:

- Duration: X minutes
- Task record: path

Calculate duration from the recorded start and end timestamps.

Keep detailed changes, verification results, measurements, failures and remaining work in the task record. Do not reproduce the task record in the final reply.
# Flowork — task management protocol

## 0. Enter

Follow the steps in chronological order. Apply requirements relevant to the assignment.

**First action:** capture the start time from the system clock, including UTC offset, before substantive file reads, investigation, planning or implementation.

The owner may override individual workflow requirements.

## 1. Prepare

### Record

Use one primary document per task.

For implementation tasks, create:

`tasks/current/<type>-<name>-<MMDD-HHmm>.md`

Use a short type (`feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `ui`, etc.) and a 2–4 word name.

For design, investigation, audit, review, evaluation or experiment tasks, use the requested deliverable or report as the task record. If no destination is specified, use the task record naming convention above. Do not create a separate administrative record.

Initialize the document before substantive work with:

- Agent name.
- Started: the timestamp captured at entry.
- Original prompt verbatim, redacting secrets.
- Concise requirements checklist for implementation tasks.

Append scope-changing follow-ups verbatim. Never edit earlier prompts.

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

Do not wait or poll. Report the tested revision and run link as CI pending.

Do not merge until required verification passes.

## 4. Close

### Resources

Preserve required deliverables and evidence.

Remove disposable task-owned scratch and temporary files. This cleanup is preauthorized.

Report the path, size and reason when retained task-owned artifacts exceed 100 MB in total.

Never clean shared targets, shared caches, another agent's files or pre-existing work without authorization.

Leave no unaccounted task-owned repository changes.

### Record and commit

Record verification evidence once.

Archive records created under `tasks/current/` to `tasks/archive/`. Deliverables with an explicitly requested destination remain there.

Record Completed from the system clock, including UTC offset, immediately before the closing commit or final report.

Commit completed implementation changes and records. Document-led tasks use record-only commits when their deliverables belong in the repository.

### Report

For implementation tasks, place one concise current report at the top of the task record and reuse it as the final reply:

- Outcome: done, partly done, not done or blocked.
- What changed:
- How:
- Verification:
- Left over: failures, unverified work and decisions.

For document-led tasks, the deliverable is the report. The final reply summarizes its conclusions, location and unresolved issues. Do not reproduce the full document or write a second report.

Include before-and-after measurements when required by preparation.

For tasks that modify the repository, report the final working tree state and ownership of any remaining uncommitted changes.

Omit inapplicable fields.

# Working in this repo (Flowork workflow protocol)

## Always

- Never overwrite or commit changes you didn't make.
- Confirm before destructive, hard-to-undo or externally visible actions (deleting, rewriting history, pushing, merging, posting).
- No unrequested features or refactors. Report unrelated bugs without fixing them.
- Fix root causes, not symptoms; ask if that widens the scope.
- A bug fix gets a regression test that fails without the fix.
- Report failures, skipped or unverified work, and decisions made without guidance.

## Documentation

- Update only the task record by default; ask before modifying other documentation unless explicitly requested.
- `MAP.md` may be consulted for navigation but must not be modified without explicit permission; report material inaccuracies instead.

## 1. Size the request

- **Small:** Clear, contained, easy to undo. Implement, test, commit and stop. No task file required.
- **Substantial change:** Several requirements, design decisions or real risk. Follow steps 2–5.
- **Substantial investigation:** Debugging, audit, review or experiment. Follow steps 2, 4 and 5.

## 2. Record

Create `tasks/current/<type>-<name>-<MMDD-HHmm>.md` with a short type (`feat`, `fix`, `debug`, `refactor`, `perf`, `test`, `docs`, `audit`, `evl`, `exp`, `ui`...etc) and a 2–4 word name for the task.

Record:

- Agent name.
- Started and Completed from the system clock, including UTC offset; record Completed just before the closing commit or final report.
- Original prompt and scope-changing follow-ups verbatim, redacting secrets; never edit earlier prompts.
- Requirements checklist, kept concise. Investigations need only the prompt, timestamps and report.
- Plan or log major implementation steps only when needed for coordination, checkpointing or incremental commits.

## 3. Commit

Commit without asking, except investigations, which are not committed unless requested. After each major functional edit passes local tests, commit it with the task record using the wording of its plan step, log entry or checklist item; update the wording if the implementation differs.

If local verification cannot cover the risk, use CI on a work branch when pushing is authorized. Do not wait or poll. Report the commit and run link as CI pending. Do not merge until it passes.

## 4. Verify and close

- Tick requirements only when implemented and verified; leave unverified requirements unticked and explain why.
- Don't duplicate evidence per checklist item. If locations or verification results are worth recording, record them once — in the report when there is one, otherwise in the closing note. Small tasks need neither.
- Archive finished tasks, including investigations, under `tasks/archive/` before the closing commit or final report.

## 5. Report

One concise current report per task file, at the top and reused as the final reply:

- Outcome: done, partly done or not done.
- What changed:
- How:
- Verification:
- Left over: failures, unverified work and decisions.

Include binary size before and after only for a new dependency or large feature; measure release builds with the same command and platform, taking the baseline before editing. Omit inapplicable fields entirely.

## Verification and CI

- Unix development and verification use the persistent Linux-native WSL checkout `/home/blacketherjojo/src/gev` with its native ext4 Cargo target, never `/mnt/c`; see `docs/ENGINEERING.md` for the commands.
- Intermediate Unix corrections use the scoped development lane: `gh workflow run test.yml --ref <branch> -f scope=unix-dev`.
- Milestone acceptance requires `scope=full` at the exact implementation revision (`gh workflow run test.yml --ref <revision> -f scope=full`); a `scope=unix-dev` run is not milestone acceptance.
- Preserve full main-branch and pull-request verification: `main` pushes and pull requests run the full 12-job matrix automatically; do not weaken or bypass it.



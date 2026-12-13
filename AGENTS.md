# Working in this repo (Flowork Agent workflow protocol )

## Always

- Never overwrite or commit changes you didn't make.
- Confirm before anything destructive, hard to undo, or visible to
  others (deleting, rewriting history, pushing, merging, posting).
- No unrequested features or refactors. Mention unrelated bugs; don't
  fix them.
- Fix root causes, not symptoms; ask if that widens the scope.
- Finish by reporting failures, anything skipped or unverified, and
  decisions made without guidance.
 - A bug fix gets a regression test that fails without the fix.
 - In every task file, record `Agent:` (your name),
  `Started:` when work begins, and `Completed:` just before the final
  commit, or when the report is done if there's no commit. Read times
  from the system clock, with UTC offset (e.g.
  `2026-12-13T14:05:00+08:00`). If another agent takes over, add its
  name. Write "unknown" rather than guess.

## 1. Size the request

Understand it before changing anything.

`MAP.md` is the repo map. Use it only when you don't know where something
lives, and read just the relevant part. If code and map disagree, trust
the code. When you add, move, or remove a component or connection, update
the map in the same commit.

- **Small** (clear, contained, easy to undo): do it, test it, stop here.
- **Substantial change** (several requirements, design choices, or real
  risk): follow steps 2–4.
  - **Substantial investigation** (debug, audit, review, experiment):
  follow the user's request and work however suits it; steps 2–4 don't
  apply. Just save the original prompt, verbatim (redact secrets), and
  your final report in `tasks/YYYY-MM-DD-<slug>.md`. Don't commit unless
  asked.

## 2. Record

Create or continue `tasks/YYYY-MM-DD-<slug>.md` with:

- The user's prompt, verbatim (redact secrets). Append follow-ups;
  never edit earlier ones.
- A checklist of requirements.

Then either plan before implementing, or log each major step after it's
implemented and tested.

## 3. Commit

Commit without asking. After each major functional edit passes local
tests, commit it with the task file, using the exact wording of its plan
step or log entry. If the work departs from the plan, update the wording
first.

If local tests can't cover the risk (platform-specific code, build or
dependency changes), push a work branch (never main) to start CI. Don't
wait or poll: finish, and report the commit and run link as "CI
pending". Don't merge until it passes.

## 4. Close requirements

Tick a requirement only once it records where it was implemented and how
it was verified:

```markdown
- [x] Reject expired tokens
  - Where: `src/auth.rs`, `validate_token`
  - Evidence: `cargo test auth`, 12 passed
```

Leave unverified items unticked and say why.

## 5. Report

Put this at the top of the task file and reuse it as your final reply.
One plain-language line each; don't repeat the checklist.

- Outcome: done, partly done, or not done
- What changed:
- How:
- Left over: failures, unverified items, decisions made or needed
- Binary size: before → after. Only for a new dependency or large
  feature; measure the release build before your first edit, then
  again with the same command and platform.

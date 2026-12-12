# Working in this repo

Read "Start here" first, and the description and the
relevant node of `MAP.md` (the repo map, kept separate
from this protocol); the other sections when the work
reaches them.

## Start here

If `tasks/` does not exist yet, this repo is new to the
workflow: skip the resume checks and start at step 2; they
apply from the first task folder on.

1. `git status`. If there is an active task folder and the
   tree is dirty, the last agent stopped mid-group; its
   `notes.md` should say where, and if it doesn't, record
   what you find there first. If there is no task folder,
   uncommitted changes are pre-existing work, probably the
   user's: do not touch, revert, or commit them; work
   around them or ask.
2. Find task folders by `status:`: `active` — resume or
   start it; `awaiting-evaluation` — the evaluator's turn,
   otherwise leave it and say so, do not add groups or a
   duplicate folder; `paused` — resume only if told. None:
   a small fix needs no folder; anything larger starts
   one. Several live tasks: ask the user unless the
   request names one.
3. To resume, read `index.md`, the request file behind the
   next pending group, and the latest `notes.md` entries.
   Skip completed groups unless the next one depends on
   them.
4. `git log`: each ticked group needs a commit with
   `Task: <slug>` and `Group: <group id>` trailers. Record
   and resolve any mismatch before continuing.
5. Continue at the first unticked step. Read only the map
   node it touches.

A small fix: one component, one commit, a regression test,
and no change to credentials, install/update/recovery, a
component boundary, or a public contract.

## Repo map

The repository map is a separate document, `MAP.md`,
kept beside this file — not part of the workflow
protocol. Read its description and the node your work
touches; update it in the same commit whenever a group
changes the repo's shape (see "Updating the map").

## How to work

Find which map node the request touches and how it connects
to the rest. Stay in that component, going only as far as
its callers, tests, and connections require. Unneeded
exploration is a cost, not diligence.

The plan is the handoff. Spend planning effort on a precise
done-when and on groups that can each be verified and
reverted alone. Explore first or plan first, as long as the
checkpoints hold.

A medium task is a flat list of groups; a large one sorts
them into phases that each deliver something verifiable.
Detail falls off with distance: concrete steps for the
current group, a one-line name for the next one or two, a
phase name for later work. Write a group's steps when it
starts.

Commit each group as `<slug> <group id>: <group name>` with
`Task: <slug>` and `Group: <group id>` trailers, after
running the affected packages' tests, with counts per
package. If tests fail, say so and leave the group
unticked. Each group ships its tests; a bug fix gets a
regression test that fails without the fix.

Prefer std and crates already in the tree; justify a new
dependency in its commit. No unrelated refactoring inside a
group. Replace a simpler mechanism only when a measurement
says so.

`notes.md` is for decisions, surprises, and blockers, not a
per-action log; git and step ticks already record actions.

### Checkpoints

Whatever your order of work:

1. Before the first code edit, the folder holds the verbatim
   request, a done-when, and the next group with steps.
2. A group's steps are written when it starts; its line is
   ticked, with test evidence, in its own commit. Plan
   edits normally ride along in group commits.
3. A plan change gets a dated note and a `revision:` bump.
   A standalone `<slug> plan r<n>` commit is made after an
   evaluation round, or before a crucial or hard group —
   not at every step.
4. When work stops, the group is committed or `notes.md`
   records what is uncommitted and where. Push before
   handoff or evaluation, unless told local-only; merge or
   release only when the user says.

## Task folders

```text
tasks/
  YYYY-MM-DD-<slug>/
    index.md        status, interpretation, plan, close-out
    R1.md, R2.md…   each request verbatim, never edited
    notes.md        dated, append-only
    evaluation.md   evaluator's report, when triggered
  archive/          finished task folders
```

Redact secrets from requests.

`index.md`:

```markdown
---
id: <slug>
status: active
base: <short hash the task started from>
revision: 1
requests: [R1]
evaluation: not-needed
related: []
---

# Interpretation (current)

Scope:
Out of scope:
Assumptions:
Done when:

# Plan

## P1: <phase name>
- [ ] G1 (R1): <group name>
  - [ ] S1: <step>
- [ ] G2 (R1): <group name>

# Close-out
```

Request files start `# R<n> — YYYY-MM-DD`, then the request
quoted verbatim. Note lines: `- YYYY-MM-DD [G<n>]: <text>`,
group optional.

Keep this grammar exact. A loose grammar cannot be adopted
by tooling later; an exact one can:

- `status`: active | paused | awaiting-evaluation | done
- `evaluation`: not-needed | pending | accept |
  accept-deferred | not-yet
- Phase: `## P<n>: <name>` under `# Plan`, large tasks only.
- Group: `- [ ] G<n>[a-z] (<sources>): <name>`, sources
  being request or evaluation ids (`R2`, `R1,E1`). Ticked
  groups end ` | tests: gev-cli 221 pass (local)`, more
  packages comma-separated. Label counts `(local)` or
  `(CI)`; CI runs before evaluation or acceptance, not
  per group.
- Step: two-space indent, `  - [ ] S<n>: <text>`.
- One item per line, never wrapped. Group ids continue
  across phases.
- No commit hashes in the folder; `Task:`/`Group:`
  trailers link groups to commits.

When the work is accepted, the evaluator or the user sets
`status: done` and moves the folder to `tasks/archive/`,
directly or by telling an agent to do it.

## Changing a plan

Requests and completed groups are never edited, unticked,
or renamed; pending work may change freely.

- Same component and done-criteria: add `R<n>.md`, groups
  tagged `(R<n>)`, a note on the changed interpretation,
  and a revision bump.
- New done-criteria, another component, or a follow-up
  after completion: a new task folder, linked via
  `related:`.
- To insert before a pending group, suffix it (G2a); never
  renumber.
- Correct completed work with a new group naming what it
  supersedes. A revert is also a group.
- If discovery changes scope or done-when, ask the user and
  note the decision and reason.
- Pause by setting `status: paused`, with the reason and
  resume condition in notes. Cancel by deleting the
  folder; if it was committed, commit the deletion as
  `<slug> cancelled: <reason>`.
- If a change arrives mid-group, finish the group if close;
  otherwise meet checkpoint 4.

## Close-out and evaluation

When the groups are done, fill the close-out briefly:

- Outcome: done-when met, partly met, or not met.
- Verified: tests and checks per package, with counts,
  labelled local or CI.
- Not verified: platforms, paths, cases not exercised.
- Deviations: from the interpretation, and why.
- Left over: follow-ups, known defects, decisions needed.

No separate implementation report; standalone reports are
for audits, benchmarks, and investigations. Keep a
temporary script only if it is sophisticated and likely
useful again: move it to `scripts/` with a short header
comment saying what it does. Delete the rest.

A different agent in a fresh session evaluates work that
touches credentials/security, install/update/recovery, a
component boundary, or a public contract; work that is
large or multi-phase; or work facing a human acceptance
gate. Set `status: awaiting-evaluation` and
`evaluation: pending`.

The evaluator first reads only the request files, the
interpretation and plan, the group commits and diff, and
the map node, not `notes.md` or the close-out, so it judges
against the request rather than the implementer's story. It
verifies the declared counts against CI for the exact
commit; where evidence is local-only, missing, or
mismatched, it re-runs the affected tests itself. It checks
the tests cover the done-when and probes black-box where
needed. It fixes
nothing and commits only `evaluation.md` and the
`evaluation:` value; temporary repro scripts are fine.

`evaluation.md` gives a verdict and findings by severity;
a blocking finding needs reproducible evidence. Round n's
findings become groups tagged `(E<n>)`, each with a
regression test, and re-evaluation covers only the delta.
Passing tests or evaluation is not human acceptance.

### Remote verification

Run affected tests locally before completing a group. Select additional verification according to the scope and risk of the change.

When remote CI is required, submit it after pushing the relevant revision. Continue with any remaining documentation, task records, and close-out work while CI runs independently.

Do not block an agent session solely to wait for remote checks. Do not repeatedly poll pending CI jobs.

Record the CI run reference, tested revision, and verification status. Pending checks belong under "Not verified" until their results are available.

The evaluator verifies remote results against the exact implementation revision. If checks remain pending, perform available independent review and defer the final verdict rather than waiting.

Failed checks become correction work. Required checks must pass before acceptance, merge, or release.

## Updating the map

If a group changes the repo's shape (a component, engine,
binary, or connection added, moved, renamed, split, or
removed), update `MAP.md` in that commit: new nodes get new
numbers, existing ones keep theirs, and refresh the stamp.
The map carries no line counts; do not add any — numbers
that drift belong to generated output, not to the map.

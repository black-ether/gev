# Documentation Responsibility Cleanup — gev

- Agent: Ether
- Started: 2026-12-15T19:52:11+08:00
- Completed: 2026-12-15T19:54:23+08:00 (implementation + local verification;
  awaiting evaluation)
- Baseline: `cli-daemon-g1` at `fd172f9`, plus Jojo's uncommitted replacement
  `AGENTS.md` (uploaded file, SHA-256 `b2b11cbd…`), which is part of this task.

## Report

- Outcome: done — committed and pushed, awaiting evaluation. Not merged.
- What changed: `AGENTS.md` replaced with Jojo's uploaded revision;
  `MAP.md` rewritten as a concise architecture/navigation map;
  two source comments added where MAP knowledge had no comment at the
  responsible code; no other files changed.
- How: audited every MAP.md claim slated for removal against the source;
  nearly all of it was already carried, more precisely, by existing
  module/function comments, so it was deleted rather than transferred.
  Only two genuine gaps received new comments (below).
- Left over: full behavioural test suite not run, per instructions
  (documentation/comments only). `cargo fmt --check` fails repo-wide at
  HEAD as well as after this change (pre-existing; the diff set is
  identical apart from line-number shifts from the added comments), so
  no formatting regression was introduced and none was fixed. Remaining
  documentation inconsistencies are listed at the end. The task file
  stays in `tasks/current/` because the task is awaiting evaluation,
  not accepted.
- Binary size: n/a — no new dependency or large feature; documentation and
  comments only.

## Prompts (verbatim)

### Prompt 1 (2026-12-15 19:49)

> # Documentation Responsibility Cleanup — gev
>
> ## Objective
>
> Reduce documentation density, duplication and maintenance overhead. Establish clear responsibilities for repository documentation and source comments.
>
>
> replace the agents.md with the one i send you at 7ddca61 ,  and wait for my next instruction

(Follow-up in the same turn supplied the replacement file itself,
uploaded as `AGENTS-b2b11cbd.md`; it was installed as `AGENTS.md`,
verified byte-identical by SHA-256, and left uncommitted pending the
next instruction.)

### Prompt 2 (2026-12-15 19:51)

> ## 1. MAP.md
>
> Review and simplify MAP.md into a concise architectural and repository navigation map.
>
> Retain:
>
> - Architecture and ownership boundaries.
> - Component responsibilities.
> - Relationships and dependency directions.
> - Primary navigation paths.
> - Important architectural invariants.
>
> Remove or relocate:
>
> - Detailed field and method inventories.
> - Function-level implementation descriptions.
> - Historical implementation narratives.
> - Test inventories and verification results.
> - Binary size measurements.
> - Temporary implementation details.
> - Information already documented elsewhere.
>
> Each component description should normally require only one or two sentences. Prefer concise tables, trees and relationship diagrams over dense paragraphs.
>
> The map should explain where things are and how they relate, not reproduce the implementation in prose.
>
> ## 2. Source comments
>
> Review valuable technical knowledge removed from MAP.md.
>
> Where necessary, preserve non-obvious contracts, invariants, ownership rules and design rationale in comments beside the responsible code.
>
> Follow gev's existing comment conventions and structural hierarchy.
>
> Do not mechanically transfer every removed paragraph into source comments. Avoid redundant explanations and descriptions of self-explanatory code.
>
> ## 3. PLAN.md
>
> Treat PLAN.md as the maintainer's roadmap, not an agent instruction document.
>
> Remove requirements from agent instructions and task templates that make reading or updating PLAN.md part of routine task execution.
>
> Preserve the existing roadmap content.
>
> The assigned task file should contain sufficient information for an agent to execute its assignment without interpreting the broader development roadmap.
>
> ## 4. Constraints
>
> Documentation and source comments only.
>
> Do not change executable logic, APIs, test assertions, dependencies or application behavior.
>
> Do not reorganize source modules or rewrite the development roadmap.
>
> ## 5. Verification
>
> Verify that production and test code tokens remain unchanged, excluding comments.
>
> Run formatting and compilation checks. Do not repeat the full behavioral test suite for documentation-only changes.
>
> Report:
>
> - Documentation sizes before and after.
> - Information removed, relocated or retained.
> - Source comments added or revised.
> - Agent instructions and task templates updated.
> - Remaining documentation inconsistencies.
>
> Commit and push. Stop at awaiting evaluation.

## Checklist

- [x] AGENTS.md replaced with Jojo's uploaded file (done in Prompt 1 turn;
      committed as part of this task)
  - Where: `AGENTS.md`
  - Evidence: SHA-256 of the installed file equals the upload
    (`b2b11cbd…`); 93 lines / 4,160 bytes (previous committed version:
    86 lines / 3,228 bytes)
- [x] MAP.md simplified to a concise architecture/navigation map
  - Where: `MAP.md` (rewritten)
  - Evidence: 435 lines / 23,956 bytes → 174 lines / 7,964 bytes
    (measured, −67% bytes). Retained: package table + dependency
    diagram, one-to-two-sentence component responsibilities, primary
    navigation trees, cross-component invariants, config-root layout,
    repo-support pointers
- [x] Valuable knowledge removed from MAP.md audited against source;
      non-obvious contracts/invariants preserved as comments beside the
      responsible code where not already present; no mechanical transfer
  - Where: audit of `cli/src/main.rs` (rrg mirror/hash contract — already
    commented), `cli/src/daemon.rs` (Finished→Released→EOF, pid tuple,
    detached-turn acknowledgement — already commented),
    `cli/src/daemon/unix.rs` (fixed `/tmp` endpoint — already commented),
    `cli/src/update/transaction.rs` (install→registry lock order —
    already commented at the recovery entry), `ai/src/paths.rs`
    (config-root chain + keyring namespacing — already commented),
    `ai/src/profile.rs` (closed regime, no key material — already
    commented), `ai/src/client.rs` (freshness gate, no-substitution —
    already commented), `ai/src/statefile.rs` (two owners, one
    machinery — already commented), `src/model.rs` (tier producer
    contract — already commented), `tui/src/commands.rs` (registry
    invariants — already commented)
  - Added (the only two gaps): `cli/src/daemon.rs` — why the daemon is
    keyless-only (no credential material crosses the IPC boundary), at
    `KEYLESS_ONLY`; `cli/src/extensions.rs` — the extension spawn
    contract (argv-only, cleared environment unless the inherit-env
    grant was approved, only `GEV_EXTENSION_DATA_DIR` added), at
    `dispatch_at`
- [x] PLAN.md treated as maintainer roadmap: no routine read/update
      requirement remains in agent instructions or task templates;
      roadmap content itself untouched
  - Where: `AGENTS.md` §1 already states the rule in Jojo's replacement
    (do not read or update PLAN.md unless explicitly requested) — kept
    as-is. Searched `AGENTS.md`, `docs/ENGINEERING.md`, `docs/HANDOFF.md`,
    `README.md` and the active task files: no other agent instruction
    or template makes reading/updating a plan document routine. No
    task-template file exists in this repo.
  - Evidence: `docs/A9-PLAN.md` (the actual roadmap file; 972 lines /
    53,947 bytes) is untouched — not in this commit's diff
- [x] Constraints held: documentation and comments only
  - Evidence: comment-stripping token comparison (string/raw-string
    aware lexer) — `cli/src/daemon.rs` 17,428 tokens and
    `cli/src/extensions.rs` 5,905 tokens, identical before/after
- [x] Verification: code tokens unchanged excluding comments;
      formatting and compilation checks run; full suite not run
  - Evidence: `cargo check` exit 0 for gev-cli (+gev-ai), gev-editor
    and rrg (each captured to a file, cargo's own exit code).
    `cargo fmt --check` exits 1 in all four packages both at HEAD and
    after this change, with an identical diff set (only line numbers
    shifted by the added comments) — pre-existing, not introduced here
- [x] Report: sizes, removed/relocated/retained, comments, instruction
      updates, remaining inconsistencies — this file, below
- [x] Commit and push on `cli-daemon-g1`; stop at awaiting evaluation
  - Evidence: commit recorded in the push output; branch not merged

## Information removed, relocated, retained

- Removed from MAP.md (already documented at the responsible code or
  in task records): per-file function/method inventories for all four
  packages; the PG6 daemon lifecycle narrative (metadata tuple,
  detached-turn mechanics, lifecycle state machine) in prose form;
  C1/C2/C3.x milestone annotations; the `scripts/measure-cli-daemon.py`
  and `scripts/verify-pg6-windows.py` descriptions; the dated
  "Map at `d9b024a`" provenance header.
- Relocated: nothing was mechanically transferred. Two invariants
  that existed only in MAP.md prose received new comments at the
  responsible code (daemon keyless-only rationale; extension spawn
  environment contract) — listed in the checklist.
- Retained in MAP.md: system diagram and package/dependency table,
  component responsibilities, primary navigation paths, and the
  cross-component invariants (dependency direction, subprocess-only
  gev↔rrg with hash verification, daemon authority + dispatch-time
  freshness recheck, registry dispatch, one config root, one state
  file/two owners, profiles carry no key material, credentials never
  cross upward, rejected provider blocks, one journaled update
  machinery with install→registry lock order).

## Remaining documentation inconsistencies

1. The old MAP's cross-component section claimed a client whose
   provider config or proxy environment differs from the daemon's is
   refused before dispatch. That was superseded by the PG2 daemon-
   authority contract (the daemon resolves at dispatch; network
   configuration is the executing runtime's own). The new MAP states
   the current contract; no other live document was found repeating
   the old claim, but `docs/` was not exhaustively audited.
2. There is no root `PLAN.md`. The roadmap is `docs/A9-PLAN.md`;
   `AGENTS.md` (Jojo's text) names `PLAN.md`. Left as Jojo wrote it —
   his call whether to rename the reference or the file.
3. `docs/ARCHITECTURE.md` (998 lines, A8i.1/A8j baseline) and
   `docs/CURRENT.md` (455 lines, A9-era, states branch `main`)
   substantially duplicate the territory MAP.md covered and are
   stale relative to the daemon/profile work. Outside this task's
   assigned scope (MAP.md, comments, agent instructions); flagged
   for a future documentation pass.
4. `ai/src/gevcard.rs`'s module header still narrates its E1–E4
   stage history, including an E1-scoped "NOT installed in any host"
   paragraph that the same header's E4 paragraph supersedes. It is
   labelled by stage, so it is history rather than a false current
   claim; not rewritten here, flagged for the same future pass.

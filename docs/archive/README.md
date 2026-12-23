# docs/archive — historical records

Everything here is **historical**: completed checkpoint records,
superseded plans and early-development documents. These files are
evidence and rationale — they explain why the current implementation
looks the way it does. They are **not** implementation instructions.
Where an archived record disagrees with the current code, the code
and current documentation ([MAP.md](../../MAP.md),
[ENGINEERING.md](../ENGINEERING.md)) take precedence.

Nothing in this archive was deleted during the 2026-12-09 cleanup;
files were moved here intact from the repository root so the root
stays readable. Git history preserves the original locations.

## Historical development snapshots

- [ARCHITECTURE.md](ARCHITECTURE.md) — A8-era architecture reference,
  superseded for current navigation by [MAP.md](../../MAP.md).
- [CURRENT.md](CURRENT.md) — A9 development checkpoint (2026-12-10/11).
- [HANDOFF.md](HANDOFF.md) — 2026-12-09 development handoff.

## checkpoints/

Per-checkpoint recovery and verification records from the A6–A8
programmes (provider management and credential storage, the gev-ai
extraction, the standalone `gev` CLI, and selection-based AI
editing), plus the standalone fix records:

- `A6F2`–`A6H-RECOVERY.md` — provider/credential programme records.
- `A6G-MANUAL-VERIFICATION.md`, `A8-MANUAL-VERIFICATION.md` —
  manual verification scripts used for the Windows acceptance
  passes.
- `A7A`–`A7F-RECOVERY.md` — gev-ai extraction records.
- `A7B-WINDOWS-FAILURE-RECORD.md` — the non-blocking test-fixture
  socket failure on Windows; the origin of the blocking-socket
  fixture rule in `docs/ENGINEERING.md`.
- `A8A0`–`A8I1-RECOVERY.md` — the standalone-CLI programme records
  (routing, first-run setup, freshness gate, `gev model`, pipes and
  document context, integration, `gev -c`, selection editing).
- `UNDO-RECOVERY.md` — the editor undo checkpoint.
- `MD-ENTER-FIX-RECOVERY.md`, `PANEL-SELECTION-FIX-RECOVERY.md` —
  standalone editor fix records.

Still-relevant constraints and lessons from these records were
consolidated into `docs/ENGINEERING.md` before the move; consult
the originals for full evidence, wire captures and test-by-test
detail.

## early-development/

Records from the original `rrg` build (phases P0–P6, Nov 2026) and
the viewer's first plan:

- `ASSUMPTIONS.md` — ambiguities resolved while building rrg.
- `DECISION.md` — crate, version-pinning and grammar choices.
- `REPORT.md` — the P6 final report for the original rrg scope.
- `STEP-0-PLAN.md` — the superseded first plan for the TUI viewer.

The experiment evidence those reports cite (`bench/`, `eval/`,
`results/`) was deliberately **not** moved: it is a provenance
store, and source comments still reference it in place.

Agent: Codex
Start time: 2027-01-01T18:06:08.0199240+08:00
End time:

- Outcome:

## Requirements checklist

- [ ] Validate 1–32 exact replacements against one UTF-8 snapshot and preserve untouched bytes and line endings.
- [ ] Commit through guarded same-directory replacement, with platform-specific refusals and owned staging cleanup.
- [ ] Provide bounded diagnostics naming all failing indices and actionable closest-block evidence.
- [ ] Verify the focused byte, validation, diagnostics, path, and replacement fixtures and compare release binary sizes.

## What changed

- Added a private `gev-ai` core for one existing-file edit with up to 32 exact replacements, strict argument decoding, and before/after bytes for the recorder.

## How

- Validates against one UTF-8 snapshot, maps normalized match boundaries back to raw bytes, and splices only the validated spans.
- Stages exclusively beside the resolved target and holds the original file identity until its binding, mode and bytes have been rechecked for a single replacement attempt. The Windows rename error path checks for a conflicting share-delete handle.
- Gives every failing index in a 4 KiB result. The closest-block search performs bounded diagnostic-only comparisons and suggests a targeted reread when the evidence is incomplete.

## Verification

- Windows x64, Rust 1.100.0, locked CLI release baseline at `6ba0400`: `gev.exe` was 13,904,384 bytes.
- Windows x64 focused `gev-ai` lib tests passed (14 tests), including the actual locked Windows target and symlink target fixtures.

## Left over

## Original prompt
Follow Flowork
## Source findings (feat/agent-cli-usability 6ba0400)

- Shell on by default when profile omits capabilities.shell; -a redundant, --no-shell existing opt-out; CLI defaults embedded. Leave shell/backend selection intact. Plain embedded ask gets edit by default; --no-shell and profile shell-off can still edit; edit_tool=false is independent opt-out.
- Scheduled agents share HostPromptKind::Cli + embedded driver; editor is Protocol; plain and shell-aware embedded CLI paths construct separately. Opt in explicitly at ordinary embedded CLI ask + local continuation only; shared Session default off; host permission + resolved profile switch both required. Command generation unchanged.
- Opt-in shell-from-prose branch + native nudge exist. Enforce native-only on supported CLI path even if textual_tool_calls="execute"; profiles stay readable; never translate prose into executable call.
- Fresh CLI recording uses embedded writer; local resume sync writer with sidecars; recording policy independent of shell route. One diff sidecar contract, 1 MiB ceiling both paths; preserve logging policy; keep attached writer on resume.

Risks concentrate: same-batch shell custody, Windows replacement/open-target refusal, strict provider request/replay, recording loss, source-proof revalidation. Git summaries can miss equal-numstat/equal-line-count changes — observer at shell segment boundaries, limitation described accurately.

### A1. Exact replacement, guarded write and diagnostics

- **Objective and scope.** Implement one existing-file edit with 1–32 exact
  replacements, all-or-none validation, byte-preserving output, and
  actionable bounded refusals.
- **Dependencies.** The byte, path and failure contract in design §§1–5.
  The core can be developed independently of its CLI entry points.
- **Existing code and changes.** Add a private edit implementation in
  `gev-ai`. Reuse permission and exclusive-file creation conventions in
  `ai/src/temp.rs`, replacement patterns in `session/state.rs`, and the
  existing digest code where needed. Keep one UTF-8 snapshot, normalized
  comparisons with raw offsets, and a byte-splice result usable by the
  recorder. Check every pair against the same snapshot, count overlapping
  occurrences, reject ambiguity, overlap, empty `old` and normalized no-op,
  then apply in file order. Preserve untouched bytes and BOM, assign new
  endings by ordinal, use the file's dominant ending with LF on ties, and
  keep lone CR as content. Resolve symlinks to the target and refuse invalid
  or read-only targets before staging. Use same-directory exclusive staging,
  copy mode, close before rename, and recheck target binding and original
  bytes before replacement or retries. A streaming recheck avoids a second
  file-sized allocation. File IO stays synchronous and there is no
  edit-specific file-size cap.
- **Diagnostics.** Keep matching and diagnostic candidate discovery distinct.
  Name all failing indices in a UTF-8-safe 4 KiB result and use remaining
  budget for the first detailed miss. Cap candidates, scoring and excerpt
  bytes. Handle partial-line candidates and whitespace, case and punctuation
  differences in the diagnostic pass. Label escaped, truncated and
  budget-exhausted evidence accurately. Give a copyable block when complete
  and a targeted reread instruction when it is insufficient. Distinguish
  locked, denied, missing, stale and invalid UTF-8 targets in the text.
- **Acceptance and focused verification.** Use table fixtures for BOM,
  CRLF/LF/mixed/ties, stray CR, Unicode, partial lines and EOF. Cover overlaps,
  adjacent edits, deletion, ambiguous counts, all-invalid batches, big files
  and result cap under a huge line. Use deterministic pre-rename modification
  and write-failure fixtures. Check link targets, permissions, Windows path
  forms and open-target refusal, stage cleanup, and unchanged original bytes
  on validation and supported replacement failures.
- **Complexity and recommended agent.** Large. Rust filesystem and
  text-processing specialist with Windows and Unix experience.
  
  "C:\Users\ncode\scripts\gev-docs\GEV-EDIT-TOOL-DESIGN.md" lines 1–341 (§§1–5). Skip §6 range ops and §7 recording, later milestones.
  "C:\Users\ncode\scripts\gev-docs\gev repo context overview.txt"
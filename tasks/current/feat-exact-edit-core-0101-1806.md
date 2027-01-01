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
- Stages exclusively beside the resolved target and rechecks its binding, mode and bytes before a single replacement attempt. The Windows rename error path checks for a conflicting share-delete handle.
- Gives every failing index in a 4 KiB result. The closest-block search performs bounded diagnostic-only comparisons and suggests a targeted reread when the evidence is incomplete.

## Verification

- Windows x64, Rust 1.100.0, locked CLI release baseline at `6ba0400`: `gev.exe` was 13,904,384 bytes.
- Windows x64 focused `gev-ai` lib tests passed (14 tests), including the actual locked Windows target and symlink target fixtures.

## Left over

## Original prompt

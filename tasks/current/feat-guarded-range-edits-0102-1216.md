Agent: Codex
Start time: 2027-01-02T12:16:42.5286830+08:00
End time:

- Outcome:

## Requirements checklist

- [x] Extend the native declaration and strictly decode exact and guarded range operations.
- [x] Verify inspect boundaries, raw-byte proofs and bounded stale-source and destination diagnostics.
- [x] Apply same-file range operations with guarded writes, original bytes and surviving range proof.
- [ ] Verify barrier, recording, fixtures and edge cases, and push the branch.

## What changed

- Added strict native edit forms for inspection, move, copy, delete and range replacement, with exact replacement still available by default or explicitly.

## How

## Verification

- Baseline Windows CLI release size at 0451808 was 14,112,256 bytes using the locked release build.
- The focused Windows gev-ai edit unit tests passed (32 tests).

## Left over

## Original prompt

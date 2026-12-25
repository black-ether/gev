Agent: Ether
Start time: 2026-12-26 06:55 +0800
End time: 2026-12-26 07:00 +0800

- Outcome: done — redaction removed from the editor's live dispatch preview per the PM's direction relayed by Jojo (2026-12-26). The preview now shows execution inputs verbatim and agrees with the recording.

## What changed

- `ai/src/session/observation.rs`: `DisplayField::new` no longer takes a secret set and no longer redacts — it clips and escapes control characters only. `DispatchDescription::new` drops the secrets parameter. `Session::diagnostic_field` keeps the provider-key scrub by redacting its input before constructing the field: diagnostics render error/authentication detail, which the PM's direction explicitly preserves, unlike execution inputs.
- `ai/src/session.rs`: the one `DispatchDescription::new` call site updated.
- `ai/tests/se1_shell.rs`: `se1_recording_start_before_execute_end_after_and_secret_scrubbed` preview assertions flipped to the new behaviour (live view shows `echo <secret>` verbatim); the record-side assertions (execution_start scrubbed, redactions counted) are unchanged and still pass, confirming the log boundary.
- The observation unit test was renamed to `fields_keep_input_verbatim_before_clipping_and_keep_escape_sequences_whole` and now asserts a credential-shaped string survives verbatim; clipping and escape-sequence assertions unchanged.

## Verification

- `cargo test --lib` (gev-ai): 494 passed; sole failure is this VM's known environmental gevcard `nobody` artifact, present at every baseline.
- `se1_shell` 68/68, `ai_session` 11/11, `ai_native_wire` 21/21 (cargo exit codes, untruncated output).

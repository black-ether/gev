# verify — SE2-H2 manual desktop verification follow-up

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Recorded: 2026-12-22 20:36 +08:00
- Branch: `feat/se2-host-safety`
- Base revision: `198b51ef20bf5f967e3e78508b71b97f254d5b2c`
- Machine OS observed during recording: Windows 11 Home, `10.0.26300` (build `26300`; `cmd.exe` version `10.0.26300.10251`), Windows Terminal Preview `1.26.3522.0` installed. Current installed packages/settings do not identify the terminal host used for the manual runs.

## Report

- **Outcome:** Recorded the owner's manual H2 desktop observations and inspected the generated report files. Visibility, interactive extension stdio and physical Ctrl+C behavior were consistent across the reported shells. Physical Ctrl+Break remains unverified because the keyboard has no Break key. The generated report files do not record terminal-host identity, so separate ordinary Windows Console Host versus Windows Terminal-as-default-terminal coverage is not established by this session's evidence. H-E1 finding 5 is only partially closed; do not claim the named terminal-host matrix complete.
- **What changed:** This verification record only. No production code, tests, fixture code or policy changed. No additional tests or CI were run.
- **How:** Inspected `target/h2a-probes/*.txt` produced by the manual runs, compared them with the owner's reported desktop observations and the existing H2a generated Ctrl+Break evidence, then recorded both positive observations and remaining limitations.

## Owner desktop observations (reported)

Tested across Git Bash, Windows Terminal PowerShell, legacy PowerShell and cmd; all produced consistent behavior. Shell/session identities are recorded here as reported surfaces, not as proof of terminal-host identity.

- Console parent / Parent: no additional visible window.
- Console parent / Hidden: no additional visible window.
- GUI parent / Parent: visible console window appeared.
- GUI parent / Hidden: no visible window.
- Interactive stdio: expected input echo and output.
- Physical Ctrl+C: child reported `control_handler=ok control_event=ctrl_c` and reached `PROBE_END`. The Python wrapper raised `KeyboardInterrupt`, consistent with shared-console event delivery.
- Physical Ctrl+Break: unavailable due to keyboard limitations.

## Generated report files inspected

All four files are under `target/h2a-probes/`, have `tag=manual`, and contain no terminal-host, default-terminal-setting or shell field. Timestamps are local (+08:00) on 2026-12-22.

| File | Time | Parent / policy | Key structured observations |
|---|---|---|---|
| `conhost-cp-parent.txt` | 20:32:49 | console / parent | Parent `get_console_window=0x7D03AE`, code pages `65001/65001`, `CONIN$`/`CONOUT$` open, console process count 3. Child shares the same window handle and console (count 4), piped std handles type 3, complete stdout/stderr markers, `control_event=skipped-shared`, exit 0. |
| `conhost-cp-hidden.txt` | 20:32:55 | console / hidden | Parent shares interactive console (window `0x7D03AE`, count 3). Child `get_console_window=none`, code pages `65001/65001`, `CONIN$`/`CONOUT$` open, count 1, piped std handles type 3, complete markers, `control_event=skipped-shared`, exit 0. |
| `gui-parent.txt` | 20:33:02 | gui / parent | GUI parent has no console (`get_console_window=none`, console APIs `err:6`). Child `get_console_window=0x1C0988`, code pages `65001/65001`, `CONIN$`/`CONOUT$` open, count 1, pipe stdin EOF, complete markers, `control_event=skipped-shared`, exit 0. |
| `gui-hidden.txt` | 20:33:10 | gui / hidden | GUI parent has no console. Child `get_console_window=none`, code pages `65001/65001`, `CONIN$`/`CONOUT$` open, count 1, pipe stdin EOF, complete markers, `control_event=skipped-shared`, exit 0. |

The report files contain structured console observations only. The filenames are chosen labels, not recorded host identity. There is no `wt`-labeled report file and no per-host annotation or host field. No report files were produced for the interactive stdio or physical Ctrl+C observations; those remain owner-reported interactions.

## Generated versus physical Ctrl+Break

Existing automated H2a evidence (`ai/tests/fixtures/h2a/probe_common.rs::control_self` and `ai/src/launch/windows/console_probe_tests.rs`) verifies only that a private/new/hidden one-process console can register a control handler and receive a synthetic `GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0)` call from itself with event code `ctrl_break`. It bypasses the physical keyboard and terminal-host input path and does not exercise shared interactive console delivery or wrapper/shell effects.

Physical Ctrl+Break keyboard routing remains unverified under both traditional Windows Console Host and Windows Terminal as default terminal. The synthetic API result must not be substituted for that evidence.

## Remaining evidence limitations

- Physical interactive Ctrl+Break delivery remains unverified under both named terminal hosts because the test keyboard has no Break key.
- Separate ordinary Windows Console Host versus Windows Terminal as default-terminal coverage is not established by the generated report files or by shell identity alone. The reports do not record the terminal host/default-terminal setting used for each run, and no per-host `wt` report exists. Completing that part of Plan H2's named-environment gate would require explicit host configuration and host-identified observations/reports.
- No production changes, additional automated tests, or CI dispatch were performed for this verification record.

## Original prompt (verbatim)

```text
Manual H2 verification completed.

Tested across Git Bash, Windows Terminal PowerShell, legacy PowerShell and cmd. All produced consistent behavior.

- Console parent / Parent: no additional visible window.
- Console parent / Hidden: no additional visible window.
- GUI parent / Parent: visible console window appeared.
- GUI parent / Hidden: no visible window.
- Interactive stdio: expected input echo and output.
- Physical Ctrl+C: child reported `control_handler=ok control_event=ctrl_c` and reached `PROBE_END`. Python wrapper raised KeyboardInterrupt, consistent with shared-console event delivery.
- Physical Ctrl+Break: unavailable due to keyboard limitations.

Record the actual observations and inspect the generated report files to establish terminal-host coverage. Do not infer terminal-host identity solely from shell identity.

Preserve the distinction between generated Ctrl+Break delivery and physical keyboard routing. The latter remains unverified.

Archive the verification record, commit and push it to feat/se2-host-safety. No production changes or additional CI dispatch.
```

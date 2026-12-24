# feat — CLI usability correction

- Agent: pi (DeepSeek-V4.1-Flash-1214)
- Started: 2026-12-24 22:27:06 +0800

## Original prompt

# Task: CLI usability correction

Follow Flowork.

SE3-C has been independently accepted. Start from the consolidated `shell-execution` branch and create `feat/agent-cli-usability`.

This task corrects the public CLI interface without changing the execution architecture.

## 1. Agent activation

Add `-a` / `--agent` as an invocation-level override enabling SHELL for ordinary embedded asks.

```text
gev "question"
gev -a "task"
gev -c "instruction"
gev -a --provider DeepSeek "task"
```

Requirements:

- No profile creation or modification required.
- Inherit the effective provider, model, credentials, NEED setting and other configuration.
- Preserve profile-based SHELL activation.
- SHELL remains disabled by default.
- Reject incompatible combinations explicitly.
- Integrate with existing capability freshness checks.
- Preserve automatic recording when effective SHELL is enabled.

## 2. Terminal output

Restore the existing provider/model announcement convention.

Remove routine internal execution diagnostics from normal terminal output, including dispatch IDs, capture completeness and successful custody cleanup.

Preserve those details in session recordings.

Actual failures, incomplete cleanup and unresolved custody must remain visible.

Do not implement the full progress renderer in this task.

## 3. Error reporting

Replace the generic diagnostic:

`gev: the provider request or turn reported a problem`

with actionable, bounded and redacted error information.

Preserve HTTP status and meaningful provider error details where available, including SSE errors returned after HTTP 200.

Reuse existing diagnostic infrastructure. Preserve nonblocking delivery and recording privacy guarantees.

## 4. Empty responses

Do not classify an empty content response without a valid actionable proposal as a successful answer.

Return an appropriate failure outcome and diagnostic.

Do not execute commands from reasoning, detect reasoning markers for retries, promote reasoning to content, or introduce additional orchestration.

## 5. Documentation

Update CLI help, profile help and relevant README examples.

Make `gev -a "task"` the primary documented way to invoke autonomous execution.

## Constraints

- No native tool-calling implementation yet.
- No SHELL grammar or prompt redesign.
- No new execution loop.
- No changes to host safety, custody or admission policy.
- No daemon protocol changes.
- No gevh changes.
- No unrelated refactoring.
- Preserve ordinary Q&A, NEED and command-generation behavior.

## Verification

Cover flag parsing, configuration precedence, freshness, incompatible combinations, recording defaults, error redaction, empty responses and terminal output.

Exercise the actual production CLI with a controlled provider fixture.

Run affected local regression tests and native Windows/Linux tests where relevant.

Archive the implementation record, commit and push. Stop for independent evaluation. Do not merge or wait for cross-platform CI.

Keep this a focused correction rather than another major implementation programme.

## Requirements checklist

- [ ] `-a` / `--agent` invocation-level SHELL override for ordinary embedded asks; no profile mutation; inherits effective configuration; profile activation preserved; SHELL default off; explicit rejection of incompatible combinations; freshness integration; default recording preserved.
- [ ] Restore provider/model announcement; remove routine internal execution diagnostics from terminal; keep details in recordings; failures/incomplete cleanup/unresolved custody stay visible.
- [ ] Replace generic provider diagnostic with actionable, bounded, redacted error details; preserve HTTP status and provider/SSE error details; reuse diagnostic infrastructure; nonblocking delivery and recording privacy preserved.
- [ ] Empty content response without actionable proposal is a failure with diagnostic; no reasoning execution/marker retry/promotion/orchestration.
- [ ] Update CLI help, profile help, README examples; `gev -a "task"` primary autonomous invocation.
- [ ] Verify flag parsing, precedence, freshness, incompatible combinations, recording defaults, redaction, empty responses, terminal output; production CLI controlled fixture; regression tests; Windows/Linux native tests.
- [ ] Archive record, commit, push, stop.

## Verification evidence

(pending)

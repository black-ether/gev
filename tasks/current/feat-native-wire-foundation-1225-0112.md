# feat — native SHELL wire foundation (NT1 Step 1)

Agent: Pi
Started: 2026-12-25 01:12:24 +0800 CST
Baseline: `f1bb59a` (`f1bb59a3d79b81a9138522f099a3769b513d299c`, branch
`feat/agent-cli-usability`). Pre-existing untracked owner specifications:
`docs/NT0-NATIVE-TOOL-CALLING-DESIGN-CODEX.md` and
`docs/NT1-NATIVE-SHELL-IMPLEMENTATION-PLAN-CODEX.md`.

## Original prompt

Implement Step 1 of `NT1-NATIVE-SHELL-IMPLEMENTATION-PLAN-CODEX.md` under Flowork.

Use the accepted NT0 design and NT1 plan as governing specifications.

Implement the native wire foundation only. Keep production behavior unchanged until the planned atomic cutover.

Preserve existing execution, custody, host safety, credential protection, configuration, authentication, usage accounting and tool-free request behavior.

Do not implement overflow storage, Session integration, NEED removal, Anthropic support or parallel execution in this step.

Verify the plan's exit evidence, run affected local tests and submit for evaluation before proceeding to Step 2.

Do not introduce speculative abstractions or duplicate existing infrastructure.

## Requirements checklist

- [ ] Extend `ai/src/client/{protocol,transport}.rs` with one native `shell`
      declaration, structured assistant/tool messages, bounded per-index
      assembly and a completed-response event.
- [ ] Keep fixture access before production activation; production request
      behavior remains unchanged (tool-free shape, config/auth, usage and
      logging).
- [ ] Blocking-socket fixtures cover split frames, interleaved multi-call
      responses, aliases and usage trailers, malformed/unknown/duplicate
      calls, clean and broken EOF, truncation, cancellation and bounded
      allocations.
- [ ] A partial batch admits zero calls.
- [ ] Do not implement overflow storage, Session integration, NEED removal,
      Anthropic support or parallel execution.
- [ ] Run affected local tests and submit for evaluation before Step 2.

---
id: pg2-daemon-authority
status: active
base: b56e680
revision: 1
requests: [R1]
evaluation: not-yet
related: [shared-harness-runtime, pg1-harness-consolidation]
---

# Interpretation (current)

Scope: PG2 from the accepted shared-harness-runtime assessment (as amended by R2), with R1's revisions. (a) Daemon sole configuration authority: in daemon mode the client stops resolving configuration and stops assembling the first message; it sends selection names, the question, the host system prompt, and the document acquisition outputs; the daemon resolves at dispatch, assembles the first message with gev-ai's builders under its resolved context policy, and reports the resolved provider/model in its first event. (b) Proxy: cross-process proxy fingerprint comparison and mismatch refusals are removed entirely — network configuration belongs to the executing runtime (embedded: the invoking process's env; daemon: the daemon process's env), with the transport's normal proxy env handling preserved. This is an explicitly authorized contract change (R1), superseding the assessment's admission-handshake proxy proposal and the effective-route investigation.
Out of scope: PG3 (session/turn identity, responsive cancellation), PG4/PG5, embedded-mode changes of any kind, the freshness gate in embedded mode, editor changes, gevh, scheduling, orchestration, a new crate.
Assumptions: The daemon protocol is internal to this branch's client/daemon pair (both ship as the same gev binary), so the request payload can change shape without a version-negotiation story; the v1 frame format stays. The daemon remains keyless-only (auth = "none") in this group, as today. The config fingerprint comparison disappears with sole authority; the daemon's checked aistate load, selection block, and no-silent-substitution enforcement stay server-side.
Done when: Daemon mode sends no resolved config and no fingerprints from the client; the daemon-assembled first messages and provider request bytes are byte-identical to the pre-change client-assembled ones across all three context policies (fixture harness); Hana's refusal probe classes that remain applicable (blocked selection, keyless violation) still produce zero provider requests; a daemon whose proxy env differs from the client's now serves local and proxied-remote fixture requests using its own environment; the behavior is documented (frontend proxy changes do not affect a running daemon); per-package suites pass; the task stops at awaiting-evaluation.

# Plan

- [ ] G1 (R1): Daemon sole configuration authority and runtime message assembly
  - [ ] S1: Extend the daemon request payload with the document acquisition outputs (name, language, header, rendered outline/view text) the runtime needs to assemble the first message; remove the client-resolved config and config fingerprint from the request.
  - [ ] S2: Client daemon path stops resolving config and assembling the message; it sends selection names, question, host system prompt, target, document, and acquisition outputs. Daemon resolves at dispatch, assembles via gev-ai's builders, and reports the resolved provider/model in its first event; the client's `asking …` line uses the reported identity.
  - [ ] S3: Remove the client-side freshness re-resolution in daemon mode (verify_fresh_before_dispatch's daemon call path) while leaving embedded mode's gate untouched; keep the daemon's checked load, selection block, and keyless-only enforcement.
  - [ ] S4: Tests: daemon protocol/assembly unit tests, refusal probes (blocked, keyless) still zero-request, fixture harness byte-equivalence across all three context policies in embedded/cold/warm.
- [ ] G2 (R1): Remove cross-process proxy validation; document runtime-owned network configuration
  - [ ] S1: Remove the proxy fingerprint from the daemon protocol and both sides' comparison/refusal; the daemon's transport keeps its normal env proxy handling.
  - [ ] S2: Verify against controlled fixtures: a daemon started with a proxy env the client lacks serves a local (NO_PROXY) fixture and a proxied remote fixture using its own environment; a client-side proxy change alone does not alter a running daemon's behavior.
  - [ ] S3: Document the contract (user-facing docs/help text where the daemon is described): network configuration belongs to the executing runtime; frontend proxy changes do not affect an already-running daemon; restart the daemon to pick up new proxy settings.
  - [ ] S4: Full per-package suites, fixture harness re-run, close out at awaiting-evaluation, push, submit CI without waiting.

# Close-out

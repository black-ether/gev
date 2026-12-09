# Current development checkpoint

**Branch** · `main` — the accepted baseline. **A8j (executable extensions) is COMPLETE**: A8j.4c was accepted at `3ac7b10` on `development/a8j` (2026-12-09), and that branch was merged into `main` the same day (merge `72ff072`, history-preserving; main's two unique historical merges — PR #1 `f40e575` and the `feature/tui-viewer` merge `1eefe6e` — are retained, and their tree content was already contained in the A8j line, so the merged tree is identical to the accepted A8j tree). The milestone is tagged **`a8j-complete`**.

## Accepted baseline

- Four standalone Cargo packages, three executables: `rrg` (root, tree-sitter outline CLI), `gev-ai` (`ai/`, internal AI engine library), `gev` (`cli/`, package `gev-cli`, the lightweight AI utility and primary surface), `gev-editor` (`tui/`, package `gev`, the full-screen editor). All A6–A8 features and the A8j extension architecture (manifest, registry, restricted-environment dispatch, editor-as-extension migration, Windows/Linux/macOS support) are in this tree.
- Verification of record for the accepted tree: integrated CI run [48278047604](https://github.com/black-ether/rrg/actions/runs/48278047604) passed all eight jobs (test + lifecycle × Windows, Linux, Apple Silicon, Intel macOS) — per-package counts `rrg` 259 everywhere, `gev-ai` 307/304/305 (Linux/Windows/macOS), `gev-cli` 163/159/163, `gev-editor` 612 everywhere; both dependency-boundary checks green everywhere; the independent lifecycle script passed 53/53 on all four platforms. Per-platform release footprints and the local Linux pass are recorded in the A8j.4c verification paragraph at the end of [A8J.md](extensions/A8J.md). The post-merge `main` CI run is identified in the `a8j-complete` tag annotation.
- Reusable verification assets live in `scripts/` (indexed in `scripts/README.md`): the cross-platform lifecycle verifier `scripts/extensions/a8j3d_verify.py` with its standalone probe source `scripts/extensions/probe.rs`, and the macOS probe/editor verifiers. Engineering invariants are in `docs/ENGINEERING.md`; per-stage evidence is preserved in `docs/extensions/A8J.md` and `docs/archive/checkpoints/`.

## Next objective

**A9 — packaging.** Not begun; begins only on assignment. It includes the deferred companion-download prompt and `gev update` (deferred from A8c/A8g). No release has been published and the crates.io hold remains in force.

# Vendored `.sublime-syntax` grammars — provenance

These grammars feed the viewer's syntect fallback highlighter
(`src/fallback.rs`). They are **bat's pinned copies**, not fresh
upstream checkouts: the rrg-view syntect probe (2026-12-04)
established that grammars for these languages are not in
syntect's bundled set at all, and that fresh upstream copies can
fail or degrade under syntect 5.3.0 — bat's pins are the set bat
itself ships and tests against.

Anchor for every pin below: **bat v0.27.0**
(`sharkdp/bat` @ `a1a7917e6bdceb8ba0563254b339935df914c9db`).

| File | Source | Pinned revision |
|---|---|---|
| `PowerShell.sublime-syntax` | `sharkdp/bat`, `assets/syntaxes/02_Extra/PowerShell.sublime-syntax` (bat's own converted copy; the upstream `PowerShell/EditorSyntax` repo ships only a `.tmLanguage` plist, which syntect cannot read) | bat v0.27.0, blob `3a452a643737f5bc95e11c8ca5e97b0b0ea6af81` |
| `Julia.sublime-syntax` | `JuliaEditorSupport/Julia-sublime` (bat submodule `assets/syntaxes/02_Extra/Julia`) | `3366b10be91aaab7a61ae0bc0a5af5cc375e58d1` |
| `Terraform.sublime-syntax` | `alexlouden/Terraform.tmLanguage` (bat submodule `assets/syntaxes/02_Extra/Terraform`) | `54d8350c3c5929c921ea7561c932aa15e7d96c48` |

Notes:

- `.hcl` files are highlighted with the Terraform grammar (the
  viewer maps its `hcl` language id to it). The grammar itself
  declares `hcl` in its `file_extensions`. The separate
  `HCL.sublime-syntax` in circulation is an `extends:`-only stub
  for the Terraform grammar, and syntect does not implement
  `extends`, so it cannot be used.
- **Markdown is deliberately NOT vendored.** Its closure at
  bat's pin (sublimehq/Packages @ `759d6eed9b4beed87e602a23303a121c3a6c2fb3`,
  26 files) parses, links and dumps cleanly under syntect
  5.3.0, but the grammar reaches paragraphs — and with them
  bold/links/code spans, inline HTML and top-level fenced code
  blocks — only through Sublime's `branch_point`/`branch`/`fail`
  mechanism, which syntect 5.3.0 does not implement at all.
  Shipping it would silently degrade Markdown to
  headings-and-lists-only colour. Markdown renders plain (as it
  did before the fallback existed) until syntect supports
  branching or a pre-branching grammar pin is chosen. See the
  fallback addendum in `docs/tui/STEP-0-PLAN.md`.

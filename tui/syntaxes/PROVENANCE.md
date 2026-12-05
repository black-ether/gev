# Vendored `.sublime-syntax` grammars — provenance

These grammars feed the viewer's syntect fallback highlighter
(`src/fallback.rs`). They are **pinned vendored copies**, not
fresh upstream checkouts: the rrg-view syntect probe
(2026-12-04) established that grammars for these languages
are not in syntect's bundled set at all, and that fresh
upstream copies can fail or degrade under syntect 5.3.0 —
the pins below are sets known to load and scope correctly
under it.

Anchor for the PowerShell/Julia/Terraform pins: **bat v0.27.0**
(`sharkdp/bat` @ `a1a7917e6bdceb8ba0563254b339935df914c9db`) —
the set bat itself ships and tests against. Markdown and
HTML are the exception: they come from the older revision
syntect's own bundled set is built from (see the Markdown
note below).

| File | Source | Pinned revision |
|---|---|---|
| `PowerShell.sublime-syntax` | `sharkdp/bat`, `assets/syntaxes/02_Extra/PowerShell.sublime-syntax` (bat's own converted copy; the upstream `PowerShell/EditorSyntax` repo ships only a `.tmLanguage` plist, which syntect cannot read) | bat v0.27.0, blob `3a452a643737f5bc95e11c8ca5e97b0b0ea6af81` |
| `Julia.sublime-syntax` | `JuliaEditorSupport/Julia-sublime` (bat submodule `assets/syntaxes/02_Extra/Julia`) | `3366b10be91aaab7a61ae0bc0a5af5cc375e58d1` |
| `Terraform.sublime-syntax` | `alexlouden/Terraform.tmLanguage` (bat submodule `assets/syntaxes/02_Extra/Terraform`) | `54d8350c3c5929c921ea7561c932aa15e7d96c48` |
| `Markdown.sublime-syntax` | `sublimehq/Packages`, `Markdown/Markdown.sublime-syntax` — the pre-branching revision syntect v5.3.0's bundled set is built from, **replacing bat's pin for Markdown only** (see note) | sublimehq/Packages @ `fa6b8629c95041bf262d4c1dab95c456a0530122` (the commit syntect v5.3.0 pins for its `testdata/Packages` submodule), blob `62e8c56926a3346f50cd602df96e67f0220a90c9` |
| `HTML.sublime-syntax` | `sublimehq/Packages`, `HTML/HTML.sublime-syntax` — companion to Markdown from the same revision (see note) | sublimehq/Packages @ `fa6b8629c95041bf262d4c1dab95c456a0530122`, blob `861c6cc67cd2e987fd8dcd695717b9c90fdf06ab` |

Notes:

- `.hcl` files are highlighted with the Terraform grammar (the
  viewer maps its `hcl` language id to it). The grammar itself
  declares `hcl` in its `file_extensions`. The separate
  `HCL.sublime-syntax` in circulation is an `extends:`-only stub
  for the Terraform grammar, and syntect does not implement
  `extends`, so it cannot be used.
- **Markdown: why not bat's pin.** Its closure at bat's pin
  (sublimehq/Packages @ `759d6eed9b4beed87e602a23303a121c3a6c2fb3`,
  26 files) parses, links and dumps cleanly under syntect
  5.3.0, but the grammar reaches paragraphs — and with them
  bold/links/code spans, inline HTML and top-level fenced
  code blocks — only through Sublime's `branch_point`/`branch`/
  `fail` mechanism, which syntect 5.3.0 does not implement at
  all. Shipping it would silently degrade Markdown to
  headings-and-lists-only colour, so it was stopped on that
  verification (2026-12-04). The vendored grammar above is
  the older, pre-branching revision (it contains no `branch`
  constructs), verified before wiring to scope headings,
  bold, links, inline code and fenced blocks on the same
  input where bat's pin scored zero. If syntect ever
  implements branching, revisiting bat's pin becomes
  possible.
- **HTML is a companion, not a viewer language.** The
  Markdown grammar `include`s `scope:text.html.basic` in
  several contexts (inline HTML, HTML blocks); the HTML
  syntax is in the set only so those includes resolve, and
  the fallback never selects it by name (`html` is not a
  fallback language id). The HTML grammar's own embeds of
  CSS/JS are inert without those syntaxes in the set, and
  fenced-code embeds for languages outside the set stay
  unscoped inside the fence — the fence itself still
  scopes as `markup.raw.*`.

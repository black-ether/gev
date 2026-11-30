# Tier 2 profiles

A profile is a TOML file that teaches `rrg` how to outline a language
without a tree-sitter grammar (or where the grammar will not build).
Profiles are embedded in the binary at build time (`build.rs`
discovers `profiles/*.toml`), and can be overridden or extended from
`--profile-dir` and `~/.config/rrg/profiles/` — later sources win by
profile `id`. A malformed profile is reported on stderr and skipped,
never a panic.

## Worked example

```toml
id = "perl"                    # language id: must match detect.rs
language = "Perl"              # display name (optional)
extensions = ["pl", "pm"]      # file extensions (no dot)
filenames = []                 # exact filenames (e.g. "Makefile")
shebangs = []                  # shebang interpreters (e.g. "perl")
line_comment = "#"             # line-comment marker
block_comment_open = "/*"      # block-comment opener (optional)
block_comment_close = "*/"     # block-comment closer (optional)
doc_comment_prefixes = ["///"] # informational only
decorator_prefixes = ["@"]     # lines above a declaration that belong
                               # to it (decorators, attributes, `template`)
nested_block_comments = true   # `/* /* */ */` nests (Rust, Kotlin)
heredoc = true                 # `<<EOF` lines are string content
block_style = "braces"         # braces | indent | end-keyword | tags | headings
block_open = "{"               # braces-style opener (default `{`;
                               # Clojure uses `(`)
block_close = "}"              # braces-style closer (default `}`)
end_keywords = ["end"]         # end-keyword style: closers
block_open_keywords = ["if", "def", "class", "do"]  # ... and openers
block_open_anywhere = false    # true: an opener counts anywhere in a
                               # line; false: only as the first word or `do`
reserved_words = ["if", "for"] # captured names that are not declarations

[[string]]                     # string delimiters for lexing
open = "\""
close = "\""
escape = "\\"                  # escape char; omit for raw strings
multiline = false              # may span lines (triple quotes, backticks)
raw_prefix = "r"               # `r"..."` is raw (no escapes)
hash_raw = true                # Rust `r#"..."#` (hashes are delimiters)
delim_raw = true               # C++ `R"delim(...)delim"`
template = true                # `` `...${ code }...` ``: `${}` is code

[[declaration]]
kind = "fn"
pattern = '^\s*sub\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)'
name_group = "name"            # capture group holding the name (index
                               # or `(?P<name>...)` name); used for
                               # reserved-word filtering (the rendered
                               # description is the source line itself)
level_group = "name"           # headings style only: level is the
                               # captured text's length (`###` -> 3)
eof_scope = false              # true: runs to the next declaration of
                               # the same kind or EOF (Perl `package`,
                               # Clojure `ns`)
```

Notes:

- Declaration regexes run against the *lexed* line (string and comment
  content blanked out, delimiters kept), so a `{` inside a string never
  opens a block. Regexes are Rust `regex` syntax (no look-around).
  Patterns are tried in file order; the first match wins per line.
- A declaration line must be a *declaration start*: not inside a
  multi-line string/comment/heredoc and not a continuation of the
  previous line (previous line ending in `,`, `\`, `+`, `-`, `&`, `|`,
  `^`, `->`, `=>`). Lines inside a block's brackets still qualify
  (a method inside a class body is a declaration).
- Block ends: `braces` counts the opener/closer from the first opener
  at or after the declaration line; `indent` runs to the first
  logical-start line at or below the declaration's indent;
  `end-keyword` keeps a keyword stack (at most one opener per line,
  every end keyword counts; `end` after `.`/`:` is a method call, not
  a closer); `tags` matches `<name>`/`</name>`; `headings` runs to the
  next heading of equal or higher level.
- Comment attachment: an adjacent comment block above a declaration
  (after decorator lines) becomes the section's comment (first
  sentence); license-looking text never attaches. A shebang line is
  never a comment.
- Sections then go through the shared rules (`src/rules.rs`):
  partition guarantee (top-level gaps become `code`/`comment`/
  `header` leaves), oversized splitting, tiny-run merging, and
  pre-order ids. Inner gaps stay the parent's header/trailer lines,
  as in tier 1. A profile that matches no declarations falls back to
  the generic tier (`no-sections`).
- Single-line declarations *are* sections in tier 2 (unlike tier 1,
  which requires a multi-line span), so `fn f() {}` and `sub greet {}`
  outline as leaves.

## Shipped profiles (18)

| Language | Block style | Notes |
|---|---|---|
| rust, go, c, cpp, java, javascript, typescript, kotlin | braces | JS/TS template literals; Rust `r#""#`; C++ `R"()"`; Kotlin `"""` |
| python, make, dockerfile | indent | Makefile tab rules; Dockerfile `\` continuations |
| ruby, shell, julia, perl | end-keyword / braces | Ruby `end`, shell `fi`/`done`/`esac` (+ `{}` fns), Julia `end`, Perl `sub` braces + `package` eof-scope |
| clojure | braces (`(`/`)`) | `defn`/`defmacro`/`ns` (eof-scope) |
| hcl, protobuf | braces | HCL `${}` interpolation; nested blocks |

Deliberately *not* shipped: Markdown. The profile tier only fills
top-level gaps, so prose between headings would vanish from the
outline (generic keeps it as text/code leaves). The `headings` block
style itself is implemented and unit-tested with a synthetic profile
(`tier2::tests::headings_style_nests_by_level`); the `tags` style is
likewise tested synthetically — no shipped profile uses it yet.

# Why the build got slower

The short answer: **nothing in your code changed** — the new grammar
tables landed in the binary, and link time followed. Run `cargo bloat
--release` to see the split, or read the [footprint report](https://example.com/report)
for the measured numbers. The old path is ~~still fine~~ no longer viable
at this size.

## What to do next

1. Strip the release binary and re-measure
2. Move the viewer behind a separate executable
3. Keep the AI entry point free of tree-sitter

- Lite stays a single small command
- Full keeps the structural viewer
  - grammars linked once, shared by both
- [x] measure the current split
- [ ] decide the packaging

| Binary | Size | Contains |
|---|---|---|
| `gev` | 3.7 MB | AI only |
| `gev-editor` | 47.8 MB | viewer + grammars |
| `rrg` | 44.6 MB | outline engine |

```rust
fn main() {
    let answer = gev::ask("why is this slow?");
    println!("{answer}");
}
```

> Rendering is a view, never the record — the raw markdown is what
> gets stored, so there is always a way back.

---

That's the whole story: structure when there is structure, plain text
when there isn't.

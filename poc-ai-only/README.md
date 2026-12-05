# poc-ai-only — DISPOSABLE proof of concept

A minimal one-shot AI question client: the shape of a future
`gev -a <prompt>`. It reuses gev's OpenRouter transport shape
(`tui/src/ai.rs`): the `ureq` + rustls streaming chat-completions
client, the `ai.toml` provider-config format, and the key read from
the environment variable the config names at send time.

It deliberately does **not** link rrg, Tree-sitter, Syntect,
ratatui/crossterm, or any viewer/editor code. There is no outline,
no retrieval, no agent loop, no conversation — one prompt in, one
streamed answer out, then exit.

## Usage

```
poc-ai-only [--config <ai.toml>] [--base-url <url>] [--model <slug>] <prompt...>
```

- Config: `--config <path>`, else `$GEV_AI_CONFIG`, else `ai.toml`
  in the current directory, else built-in defaults
  (OpenRouter `https://openrouter.ai/api/v1`, model
  `google/gemma-4-31b-it:free`, key env `OPENROUTER_API_KEY`).
- The API key is read from the environment variable the config
  names, at send time, and is never stored or logged.
- `--base-url` exists so the transport can be verified against a
  local mock server without a real key or network. A request to
  the real OpenRouter endpoint without a key exits with an error.
- The answer streams to stdout as it arrives; a usage line
  (`prompt=<n> completion=<n>`) goes to stderr at the end when
  the provider reports usage.

## Why it exists

To establish the achievable binary footprint of an AI-only gev:
how small the executable is when it is only the HTTP/TLS transport
and the provider config, with no viewer, editor, grammars, or
syntax highlighting. See the binary-footprint report for the
measured numbers.

## Do not depend on it

This crate is disposable. It is not wired into any workspace, not
part of the gev or rrg build, and not a production component. If the
`gev -a` direction is pursued, the production implementation should
be built from gev's own `ai.rs` (extracted properly), not from this
copy.

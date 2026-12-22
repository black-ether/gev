# gev-revue prototype (scratch)

Question: is [revue](https://docs.rs/crate/revue/3.19.0) legit as a
possible front-end GUI (really: TUI) for gev?

This is a throwaway evaluation prototype on
`scratch/revue-frontend-prototype`, based on `main` @ `af8d8c7`.
No production crate is touched. The prototype is a standalone crate
that shells out to the `gev` binary; a real front end would host
`gev-ai`'s `Session` directly (it is viewer-independent by design,
and `Session::poll` fits revue's `Event::Tick`).

## Run

```sh
cd revue-prototype
cargo run --release            # Enter asks `gev` (GEV_BIN overrides path)
cargo run --release -- --demo  # fake streaming answer, no model needed
cargo run --release -- --showcase  # charts + slider/checkbox/buttons + image gap
```

Keys: Enter = ask, `q` (empty input) or Ctrl+C = quit.

The status line reports chunk count / bytes / elapsed for the gev
subprocess, which shows whether answers stream or arrive whole
(`gev` prints the final answer to stdout, progress to stderr).

## What to judge

- Does the markdown pane follow the tail while streaming?
- Input feel: editing keys, paste, CJK width, mouse selection.
- Windows: run in Windows Terminal / PowerShell and in Git Bash
  (mintty) — revue sits on crossterm 0.29, the same pin gev's tui
  uses, so expect the same mintty limits as gev-editor.
- Build time and binary size vs the ratatui editor.

# Measurements — binary footprint investigation (2026-12-06)
All numbers MEASURED unless labelled ESTIMATE. Binaries are clean release
builds from branch `experiment/binary-footprint` @ `c36331a` unless noted.
Toolchain: cargo/rustc 1.100.0. Machine: Linux x86-64, 1.5 shared cores.

## Binary sizes (bytes; MiB = bytes / 1048576)
| binary | unstripped | MiB | stripped | MiB | strip saves |
|---|---|---|---|---|---|
| rrg | 44,583,168 | 42.52 | 43,024,688 | 41.03 | 1,558,480 (3.5%) |
| gev | 48,266,104 | 46.03 | 46,142,440 | 44.00 | 2,123,664 (4.4%) |
| poc-ai-only | 3,684,976 | 3.51 | 2,831,240 | 2.70 | 853,736 (23.2%) |

## Sections (bytes)
rrg: .rodata 37,310,124 | .text 4,194,150 | .rela.dyn 568,608 |
  .data.rel.ro 347,408 | .eh_frame 322,432 | .gcc_except_table 140,580 | .data 70,968
gev: .rodata 38,138,108 | .text 5,960,726 | .rela.dyn 679,896 |
  .eh_frame 495,576 | .data.rel.ro 418,656 | .gcc_except_table 257,264 | .data 90,704
poc-ai-only: .text 1,842,470 | .rodata 430,956 | .eh_frame 216,304 |
  .rela.dyn 119,352 | .gcc_except_table 87,760 | .data.rel.ro 78,688

## Tree-sitter grammar parser.o totals (bytes; one copy each, `size` dec column)
Sum of 23 parser.o = 36,778,110 bytes (35.07 MiB).
c-sharp 7,212,467 | scala 4,533,068 | swift 4,080,675 | haskell 3,784,094 |
cpp 3,402,756 | ruby 2,080,004 | dart 1,456,793 | typescript 1,409,778 |
elixir 1,392,005 | bash 1,307,738 | rust 1,111,596 | php 1,049,739 |
zig 691,351 | c 605,076 | erlang 503,304 | r 482,083 | python 460,748 |
java 413,393 | javascript 409,812 | go 216,448 | css 107,155 | lua 52,044 | html 11,983
Top 5 (c-sharp+scala+swift+haskell+cpp) = 23,113,058 bytes (22.04 MiB, 51.8% of rrg).
Final-binary .rodata (37,310,124) minus parser.o sum (36,778,110) = 532,014 other rodata.

## AI / TLS cost (MEASURED, repo Stage 0 note in tui/Cargo.toml)
Adding ureq + rustls + serde_json: +2,990,800 bytes (44,895,400 -> 47,886,200).
Baseline is older (gev was 44.9 MB then); the figure is the best measured
total for the AI stack. PoC .text confirms TLS dominates the AI-only
binary: rustls 478.6 KiB + ring 243.4 KiB + webpki 62.1 KiB +
rustls_pki_types 13.7 KiB = ~798 KiB; ureq 177.1 + ureq_proto 64.4 +
http 37.6 = ~279 KiB (cargo-bloat --crates, .text only).

## TUI + syntect (.text, cargo-bloat --crates on gev)
ratatui_core 43.2 KiB + ratatui_widgets 23.6 KiB + crossterm 28.3 KiB = ~95 KiB.
syntect 64.4 KiB + onig_sys 31.3 KiB = ~96 KiB.
Vendored syntaxes source (tui/syntaxes/): 160,241 bytes (5 files).
gev own code 583.3 KiB; rrg library code 486.9 KiB; std 525.6 KiB.

## Startup latency + peak RSS (median of 5 runs; Python subprocess +
## resource.getrusage(RUSAGE_CHILDREN); wall ms; RSS MiB = ru_maxrss/1024)
rrg --version:          2.02 ms, 12.42 MiB
gev --help:            13.51 ms, 12.39 MiB
rrg /tmp/small.rs:       3.07 ms, 12.34 MiB
gev --dump /tmp/small.rs: 32.89 ms, 12.55 MiB
poc-ai-only --help:     1.51 ms, 12.44 MiB
rrg pp.ps1:            40.44 ms, 12.33 MiB  (NOTE: measured on cargo-bloat rebuild; re-measure on clean build)
gev --dump pp.ps1:    251.75 ms, 12.45 MiB  (NOTE: measured on cargo-bloat rebuild; re-measure on clean build)

## Build times (clean release builds, this machine)
rrg: 3m 04s. gev: 8m 05s. poc-ai-only: 1m 16s. cargo-bloat install: 1m 17s.

## Release optimisations (MEASURED, rrg, env override — no Cargo.toml change)
Baseline rrg: 44,583,168 unstripped / 43,024,688 stripped.
LTO=fat + codegen-units=1 rrg: 42,811,608 unstripped / 42,185,832 stripped.
LTO saves 1,771,560 bytes (4.0%) unstripped vs baseline; LTO+strip saves
2,397,336 bytes (5.4%) vs baseline unstripped. LTO build time 2m 28s
(vs 3m 04s baseline). Worktree restored to the clean (non-LTO) build after.

## Startup latency, clean builds (median of 5 runs; re-measured after restore)
rrg --version: 1.97 ms, 12.38 MiB. rrg pp.ps1: 34.71 ms, 12.36 MiB.
gev --help: 13.63 ms, 12.37 MiB. gev --dump pp.ps1: 275.63 ms, 12.12 MiB.
(Earlier cargo-bloat-rebuild numbers: rrg pp.ps1 40.44 ms, gev --dump pp.ps1
251.75 ms — superseded by the clean-build numbers above.)

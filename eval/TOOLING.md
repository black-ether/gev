# CODE-R (`rrg`) eval tooling — availability check

Checked 2026-11-30 on this VM (Linux, Ubuntu 24.04 noble, shared-CPU cell,
1.5-core limit, 6 GiB memory cap, no GPU; network via egress proxy).
Nothing below was installed into a system directory: per the persistence
rule, all tools live under home (`~/.local/bin`, `~/workspace/rrg/.tmp/`)
so a VM reset cannot wipe them.

## universal-ctags (needed for E2) — AVAILABLE, installed into home

- **Not installed system-wide** (`which ctags` found nothing; no `ctags`
  package in the shell).
- **Installed version: Universal Ctags 5.9.0, compiled Sep 3 2021**
  (`ctags --version`: "Universal Ctags 5.9.0 … Compiled: Sep 3 2021,
  18:12:18", features `+wildcards +regex +gnulib_regex +iconv
  +option-directory +xpath +json +interactive +sandbox +yaml +packcc
  +optscript`).
- **How installed:** the Ubuntu `universal-ctags` 5.9.20210829.0-1 amd64
  `.deb` (731,070 bytes, SHA-256
  `e39c01992aae4208da2ca93b1fe7f4f871936a46d3d9592751aa44714d622f7e`
  — verified on download) was fetched from
  `azure.archive.ubuntu.com/ubuntu/pool/universe/u/universal-ctags/`
  and extracted with `dpkg-deb -x` into `~/.local/` (no dpkg database
  change, no system install). Debian names the binary
  `ctags-universal`; a symlink `~/.local/bin/ctags ->
  ~/.local/usr/bin/ctags-universal` makes `ctags` work on PATH.
  The `.deb` is kept at `~/workspace/rrg/.tmp/tools/universal-ctags.deb`.
- **Why not apt:** `apt-cache policy universal-ctags` returned nothing —
  `/var/lib/apt/lists/` contained only `auxfiles/lock/partial`
  (apt lists were never populated). Two `apt-get update` attempts ran
  >2 min and >5 min respectively through the proxy without finishing
  (the first was SIGTERM'd by the runtime at ~289 s; the second was
  killed by me after ~5 min with no output). apt is therefore slow/
  unreliable here; the direct-`.deb` route was used instead. No `sudo
  apt install` was run. (The shell runs as root, so privilege was not
  the blocker; a system install was deliberately avoided so the tool
  survives a VM reset.)
- **Smoke-tested:** `ctags --fields=+n -f -` correctly tags
  `corpus/ripgrep/crates/regex/src/lib.rs` (Rust `mod` entries) and
  `corpus/flask/src/flask/app.py` (Python `class Flask`, variables).
  `--list-languages` covers C, C++, Go, Rust, Python, JavaScript,
  TypeScript, HTML, Markdown, YAML, and dozens more.
- **Caveat for E2:** this is a 2021 build; upstream is at 6.x. Building
  a newer ctags from source would need autoconf/automake/libtool, none
  of which is installed here. E2 should record the 5.9.0 version
  alongside its results; the comparison is still valid, but tag
  coverage for newer language features may differ from current
  upstream.
- **Path for E2:** `~/.local/bin/ctags` (add `$HOME/.local/bin` to PATH
  if not already there).

## Local LLM server (needed for E6) — AVAILABLE, runnable (model not yet downloaded)

- **Previously installed: nothing.** `llama-server`, `llama-cli`,
  `ollama` were all absent (`which` found none; no `llama-cpp-python`
  pip package; nothing in `/usr/local/bin` or `~/.local/bin`).
  Ollama is still not installed (not needed — llama.cpp covers E6).
- **Installed now: llama.cpp b12855 (version 1.1.0-dev, build 12855,
  commit 9a278b02b), CPU-only Ubuntu x64 prebuilt binary.**
  Downloaded `llama-b12855-bin-ubuntu-x64.tar.gz` (23,598,477 bytes)
  from https://github.com/ggml-org/llama.cpp/releases/download/b12855/
  (note: the repo moved from `ggerganov/llama.cpp` to
  `ggml-org/llama.cpp`; the `v1.1.0` "latest" release carries no
  binaries — the `b12855` build release does).
  Extracted to `~/workspace/rrg/.tmp/tools/llama-b12855/llama-b12855/`
  (58 MB on disk) and symlinked into `~/.local/bin/llama-server` and
  `~/.local/bin/llama-cli`. `llama-server --version` verified from an
  unrelated working directory via the symlink.
- **Hugging Face reachability: YES.** HEAD on
  `https://huggingface.co/Qwen/Qwen2.5-Coder-0.5B-Instruct-GGUF/resolve/main/qwen2.5-coder-0.5b-instruct-q4_k_m.gguf`
  returns 302 → CDN, final 200, `Content-Length: 491400064`
  (~469 MB). The HF API also confirms the repo exists with Q2_K
  through Q8_0 quantizations. The Granite 4.0 H Micro GGUF repo
  (`ibm-granite/granite-4.0-h-micro-GGUF`) also exists with Q2_K–Q8_0
  files. **No model weights were downloaded** — reachability check
  only, per the task. Planned download location for E6 (persistent):
  `~/workspace/rrg/eval/models/`.
- **Feasibility judgement: RUNNABLE.** A 0.5B model at Q4_K_M is
  ~469 MB of weights. KV cache for Qwen2.5-Coder-0.5B at 4,096
  context ≈ 24 layers × 2 (K/V) × 2 KV-heads × 128 head-dim × 2
  bytes ≈ 24 KB/token → ~100 MB. Plus llama.cpp runtime overhead
  (~100–200 MB), total ≈ 0.8–1 GB — well under the 6 GiB cell cap,
  leaving headroom for the harness and `rrg` itself. CPU is an
  AMD EPYC 9D25 with AVX2, AVX-512F and FMA, which llama.cpp's CPU
  build uses. The only untested variable is **speed**: on 1.5 shared
  cores, expect single-digit to low-tens of tokens/sec for a 0.5B
  model — adequate for E6's short selection/classification prompts,
  not for long generations. E6 should use short prompts, a small
  context (2k–4k), and few threads (`-t 2`), and report observed
  tokens/sec. If a run is too slow, dropping to Qwen2.5-Coder-0.5B
  Q4_0/Q3_K_M or a 2k context are the levers — not a different
  selector: no substitute selector is to be used for the real-LLM leg.
- **E6 status:** the real-LLM leg CAN run on this box once the ~469 MB
  GGUF is fetched (~1 min at observed proxy speeds). It has not run
  yet because no weights were downloaded in this scout task.

## Summary table

| Tool | Status | Version / location |
|---|---|---|
| universal-ctags | Installed (home) | 5.9.0 (Sep 2021 build), `~/.local/bin/ctags` |
| llama-server / llama-cli | Installed (home) | llama.cpp b12855 / 1.1.0-dev, `~/.local/bin/llama-server` |
| Ollama | Absent | Not needed |
| GGUF model (Qwen2.5-Coder-0.5B Q4_K_M) | Reachable, not downloaded | 491,400,064 bytes on Hugging Face; fetch to `~/workspace/rrg/eval/models/` for E6 |
| apt (for future installs) | Unreliable here | Lists empty; `apt-get update` takes >5 min via proxy — prefer direct downloads into home |

## Notes

- Memory figures above are arithmetic estimates from model/file sizes,
  not host `free` readings (host-wide figures must never be quoted as
  the cell's usage).
- All downloads in this task went to persistent home paths
  (`~/workspace/rrg/.tmp/tools/`, `~/.local/`); nothing was placed in
  `/tmp` or any system directory.

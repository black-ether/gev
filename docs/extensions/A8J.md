# A8j executable extensions

**Status** · COMPLETE. A8j.1 through A8j.4c are accepted; A8j.4c was accepted at `3ac7b10` on `development/a8j` (2026-12-09) and the branch was merged into `main` the same day (merge `72ff072`), whose tree is identical to the accepted tree. The milestone is tagged `a8j-complete`. Packaging (A9) has not begun. See [CURRENT.md](../archive/CURRENT.md) for the accepted-baseline record, and the [extension user guide](README.md) for the public lifecycle and migration instructions. The verification paragraphs at the end of this document are the preserved evidence for the whole programme.

## Validated baseline

- Local branch `development/a8j` is at `382a0a8b9f7449e7ab9f3106e2a8813049843d27`, also the tip of the local `windows-w5-verify` branch. The two commits after the handoff baseline `154a6a4` cover documentation and source comments. The working tree already had a comment-only change in `build.rs`.
- Windows `cargo build --release --locked --offline` passed for all four packages. Release binaries measured `gev.exe` 5,396,480 B, `gev-editor.exe` 46,495,744 B and `rrg.exe` 42,623,488 B. Windows `cargo test --all --locked --offline` passed with 259 `rrg`, 304 `gev-ai`, 142 `gev-cli` and 612 `gev-editor` tests. The AI, CLI and editor suites required a rerun outside the sandbox after Windows security descriptor setup returned access denied. These counts match the handoff's platform delta. Linux counts and CI status are the handoff's historical results.
- The four standalone Cargo packages share `target/`. `rrg` owns the tree-sitter engine and CLI. `gev-ai` owns the AI engine and has no repository package dependency. `gev-cli` links `gev-ai`, crossterm, serde_json and Windows-only windows-sys. The `gev` package builds `gev-editor` and links both `rrg` and `gev-ai`, alongside its terminal and highlighting stack. The resolved normal dependency graphs for the CLI and AI engine pass the workflow's forbidden-crate checks on Windows. The handoff's “links only `gev-ai`” describes the internal package edge.
- `cli/src/main.rs` routes sole help/version and exact first-token `open`, `new`, `model` and retired `config` before the ask route. Command generation is selected inside the ask route. `collect_piped_stdin` duplicates the verb list and reads a pipe in the remaining cases. Editor delegation strips `open`, retains `new`, inherits stdio and cwd, and searches sibling then PATH using `is_file`. `rrg` uses that same search but invokes a separate snapshot subprocess with null stdin and captured output.
- `main` converts `args_os` to lossy UTF-8 and narrows its result to `u8` at exit. The current exact-forwarding and exact-status claims therefore need qualification for native argument encodings and Windows exit codes above 255. The editor itself parses UTF-8 arguments, which remains a limit of that executable.
- There is one parser edge the active architecture simplifies. A leading `--file <path>` stops the `-c` scan, so a following `-c` can start ordinary question text. `--file` is explicitly rejected after the instruction once command generation has been selected.
- `gev_ai::paths::config_dir_with` resolves `<home>/.config/gev` on all supported platforms, using the first nonempty `HOME`, `USERPROFILE`, or `HOMEDRIVE` + `HOMEPATH`. It has no XDG or AppData override. Both AI hosts use that root. Standalone `rrg` separately uses `HOME` for its optional profiles. Reuse `config_dir_with`, the subprocess and status handling in `run_editor`, the named lock in `gev_ai::persist::acquire_lock_guard`, and the existing snapshot path. The AI prompt, session and provider machinery are outside extension dispatch.

## A8j.1 · Manifest and dispatch

Use strict UTF-8 TOML in `extension.toml`. Declare `toml` at the pin already in `gev-ai`'s resolved closure. `contract` is the integer host contract version. `version` is a 1–64 character release label using ASCII letters, digits, `.`, `+`, `_` and `-`. `executables` maps Rust target triples to package-relative files. `commands` maps each command name to a fixed argv prefix, which may be empty. Optional `resources` lists additional package-relative files. Select the exact target recorded from Cargo's `TARGET` at build time and prepend the prefix to the caller's remaining native argv. Validate the contract before the rest of the schema. Reject duplicate keys, unknown fields, invalid names, empty executable or command tables and prefixes containing NUL.

IDs, alias names and command names are case-sensitive ASCII `[a-z][a-z0-9-]{0,63}`. Apply Windows device-name exclusions to extension directory IDs, alias filenames and every package path component on every platform. Package paths use `/` separators and ASCII letters, digits, `.`, `_` and `-`, with an alphanumeric first character in each component and no trailing dots. Reject absolute paths, traversal, case-folded conflicts, conflicts between a file and a directory, and paths reserved for host metadata. An identical executable path can serve several targets. Resource entries name individual files, including DLLs, model data and supporting binaries. The program resolves installed resources relative to its executable and the package layout. Installation needs only declared files and a local source directory.

```toml
# Official editor package
contract = 1
id = "gev-editor"
version = "0.1.0"

[executables]
x86_64-pc-windows-msvc = "gev-editor.exe"
x86_64-unknown-linux-gnu = "gev-editor"
aarch64-apple-darwin = "gev-editor-macos"
x86_64-apple-darwin = "gev-editor-macos"

[commands]
open = []
new = ["new"]
```

```toml
# Independently built executable
contract = 1
id = "example-count"
version = "1.0.0"
resources = ["data/defaults.txt"]

[executables]
x86_64-pc-windows-msvc = "count.exe"
x86_64-unknown-linux-gnu = "count"

[commands]
lines = ["lines"]
```

### Command grammar and precedence

Resolve routes before reading stdin. Sole help/version and built-in first-token commands take precedence, then an exact explicitly configured alias, then AI generation or ask. A package manifest cannot claim a top-level command.

| Form | Behavior |
|---|---|
| `gev -h`, `gev --help`, `gev --version` | Existing sole-token help and version. |
| `gev model [--help\|-h\|list\|add\|use <name> [<model>]\|rm <name>\|key <name>]` | Existing model parser owns its tail. |
| `gev config [<arg> ...]` | Existing usage error pointing to `gev model`. |
| `gev ext -h`, `gev ext --help` | Show supported extension usage. Bare `gev ext` and malformed forms return 2. |
| `gev ext install <directory> [--inherit-env]` | A8j.3a. Copy and register a local package. The optional flag authorizes ambient environment inheritance for this installation. |
| `gev ext list` | A8j.3c. Print IDs, package and contract versions, commands, and launchability to stdout in ID order, one line per registration. A damaged registration prints its diagnostic on its line, collapsed to one line, and the listing still returns 0; only a registry that cannot be enumerated returns 1. An empty registry produces an empty list. |
| `gev ext run <id> <command> [<arg> ...]` | Dispatch an installed manifest command. Everything after `<command>` belongs to the child, including flags and literal `--`. |
| `gev ext remove <id>` | A8j.3b. Unregister and remove the managed package. |
| `gev open [<arg> ...]`, `gev new [<arg> ...]` | Bind to `gev-editor/open` and `gev-editor/new` through the generic launcher. |
| `gev <alias> [<arg> ...]` | Resolve one user-written alias to an extension ID and command. All subsequent arguments go to the child. |
| `gev [<generation-flag> ...] -c <instruction> [<generation-flag> ...]` | Existing command generation. Flags are `--log`, `--provider <name>`, `--model <id>`, `--shell <name>`. The instruction is one token. A content-bearing pipe is a usage error. Combining `--file` with a leading generation `-c`, in either order, returns 2 before stdin or AI setup. A `-c` after a question has started remains question text. |
| `gev [<ask-flag> ...] [<question-token> ...]` | Existing ask parser. Leading flags are `--log`, `--file <path>`, `--provider <name>`, `--model <id>`. Question tokens join into one question and a `--`-prefixed token inside it is a usage error. A pipe supplies the document, or the question if argv supplies none. `--file` plus a content-bearing pipe is a usage error. |

The user registers `extension-aliases/<alias>.toml` under the gev config directory. Each file contains exactly `id` and `command`. For example, `extension-aliases/ocr.toml` can contain

```toml
id = "example-ocr"
command = "scan"
```

With that record, `gev ocr screenshot.png` resolves to `gev ext run example-ocr scan screenshot.png`.

There is one slot per lowercase alias. Duplicate TOML keys make the slot invalid, and the highest-priority built-in routes always win over a file bearing a built-in name. Extension command names are scoped to their IDs. An invalid alias record, missing target, unsupported package or other launch failure returns 1 and keeps the invocation out of AI routing. Removing a package leaves any alias record in place until the user removes it. The ask route keeps its path-like guard and `gev open <path>` hint. A single path-like question token, or two path-like tokens at the start, returns 2 when routed as a question. Leading ask flags continue to select the ask grammar without alias lookup.

Malformed host syntax or an invalid identifier returns 2. An absent installation, undeclared command, invalid manifest, unsupported contract or target, missing executable, or spawn failure returns 1 with a distinct stderr diagnostic. Explicit extension routes, including failed routes, never become AI requests or consume stdin. `list` returns 0 after enumeration, including broken entries with a diagnostic, or 1 if the registry cannot be enumerated.

Resolve top-level routing once over `OsString`. On the AI branch, reuse the text parsers and resolve ask versus generation and the path guard before applying the existing stdin rules. Launch the canonical absolute managed executable with an argv array and inherited cwd and stdio. Wait in the same process group or console. Return the full child status through the outer process exit path, preserving Windows 32-bit status values, and keep `128 + signal` when a Unix wait observes signal termination. Keep core status and output conventions for the AI branch. Extension stdout and stderr belong to the child.

Windows uses `std::process::Command`. Linux and macOS use `posix_spawn` by absolute path through the `libc` crate already in the resolved graph. This keeps a malformed executable from falling through to an interpreter via `execvp`. macOS preflight accepts 64-bit Mach-O executables and universal binaries containing an executable slice for the build target. Darwin validates the image at spawn.

## A8j.2 · Editor and structural retrieval

- The two compatibility bindings use the same lookup and launch as `gev ext run gev-editor open <path>` and `gev ext run gev-editor new <path>`. The official manifest forwards the open tail and prepends `new` for the create route. A missing or invalid editor returns 1 with a registry diagnostic. Built-in verbs take priority over user aliases.
- For A8j.2 verification, stage [`tui/extension.toml`](../../tui/extension.toml) as `extensions/gev-editor/package/extension.toml` under an isolated gev config directory. Place the matching `gev-editor` binary beside the manifest. When the user approves ambient inheritance, write `inherit` followed by a newline to `extensions/gev-editor/.inherit-environment`. A restricted editor inherits only the extension data path and can still edit local files. A8j.3 adds the equivalent `--inherit-env` install option. Direct `gev-editor` invocation continues to use its normal environment and linked rrg library.
- `contract = 1` governs launch compatibility. V1 supports shared `ai.toml`, `state.toml` and credential semantics for coordinated core/editor releases tested together. Other AI-aware extensions may manage their own state and credentials. Access to shared gev AI files requires explicitly documented and tested compatibility with the relevant releases.
- Distribute `rrg` separately as the existing standalone CLI. Keep sibling-first, then ordered PATH lookup for structural retrieval. Make the selected candidate absolute before launch so the OS uses that file. The editor package needs no `rrg` executable. The CLI treats the selected binary as a trusted tool and invokes it only for eligible `--file` snapshots using `rrg --json -d 32 <snapshot>`. Keep stdin null, captured JSON, and hash and line-count verification. Missing, execution failure and malformed output retain distinct notes and plain-document fallback. Extension registration does not add PATH entries or select an outline engine.

## A8j.3 · Local lifecycle and trust

```text
<gev config directory>/
  extensions/
    .registry.lock             # stable advisory lock for registry operations
    <id>/package/extension.toml
    <id>/package/<declared executables and resources>
    <id>/.inherit-environment  # optional user approval, outside package payload
  extension-aliases/
    <alias>.toml              # explicit user registration
  extension-data/
    <id>/                     # persistent extension data
```

A package is a local directory holding the manifest, declared native executables, and declared resources. A multi-target package includes all listed files. Validate Windows `.exe` and Linux native executables for the selected target and require Unix execute permission. A rejected binary or malformed executable fails without an interpreter. A8j.1 validates the selected executable and the resource paths and files on lookup. A8j.3 copies the manifest and declared files, preserving their relative paths and executable modes. The launcher creates the writable data directory on first explicit run and supplies its absolute path as `GEV_EXTENSION_DATA_DIR`. The registry requires an absolute config root from the shared home resolver. An absent or relative home disables alias lookup. Explicit extension routes diagnose an unavailable root. Other core routes remain available.

- **Install and register** · Acquire the advisory lock on `extensions/.registry.lock`, then check that the ID is vacant. Copy the validated manifest and all declared files into a private `.install-…` directory on the registry filesystem. Reject links and Windows reparse points, create new destination files, and validate the staged native executable for the current target. Publish the complete installation directory with a no-replace rename. Only a valid ID directory represents a registration. Interrupted staging can leave an ignored staging directory. An install performs no package code execution and uses an explicit filesystem source.
- **Registry lock** · The sidecar remains in place across operations. Installation holds it from the vacancy check through publication or error cleanup. Launch holds it from registration lookup through successful spawn and releases it before waiting for the child. The registry lives under the user's own configuration hierarchy.
- **Remove** · Resolve `<id>` under the managed root independently of the manifest, so a damaged package is removable. Rename the directory under the registry lock to private `.remove-…` staging. Release the lock, then delete the staged contents without following links. A failed rename leaves registration intact. If cleanup fails after rename, the command reports the leftover location and the registration stays removed. Preserve `extension-data/<id>`, aliases, shared gev configuration, the source package and OS credentials. A running child can continue on Linux and macOS after unregistration. Windows file locks may require a removal retry after the child exits. Reinstall uses a fresh explicit install and keeps the previous data.
- **Environment** · Restricted is the default. Start with an empty environment and supply the host-computed data path. Use normal ambient inheritance only with a user-approved `.inherit-environment` file containing `inherit` followed by a newline. A8j.1 supports user-managed approval in the pre-staged registry. Stage publisher files inside `<id>/package/`. Create any approval as a sibling of `package/`, which keeps a marker shipped inside the payload from granting inheritance. A8j.3 writes approval only for the user's `--inherit-env` option. Removal deletes approval with the installation. An ID conveys no publisher authenticity. Users must establish trust in the package source before granting inheritance. This policy allows the editor to use its existing provider environment variables, proxy, config and logging. The launcher never resolves keys, provider objects or credential-store handles for a child. Inherited ambient values can contain secrets. Environment filtering is not a security sandbox. Extensions run with the user's privileges and can access user-readable files and other account resources. Selective inheritance is outside V1.

## Checkpoints and acceptance

| Checkpoint | Exit criteria |
|---|---|
| **A8j.1 Foundation** | Strict manifest and resource validation, canonical and alias routing, restricted and approved inherited environments, and native subprocess launch against a pre-staged registry. Use an independently compiled fixture to check native argv, cwd, raw stdin, both output streams and exit status. Cover unavailable and conflicting aliases, invalid resources, an open input pipe, path guards, and rejection of `--file` with `-c` before setup. |
| **A8j.2 Editor migration** | Package the real editor, remove editor-specific discovery, and exercise both compatibility bindings through the generic launcher. Check `--dump`, interactive open/create, first save, selection-based AI editing, and Env and Stored provider paths. Keep `rrg` sibling/PATH and snapshot fallback tests. |
| **A8j.3a Transactional local installation** | Validate local packages and resources, stage privately, serialize competing installers, and publish without replacing an existing ID. Test failed staging, invalid files and paths, and both explicit and default environment policies. |
| **A8j.3b Removal and launch synchronization** | Use the registry lock for removal and launch resolution through spawn. Check failed and concurrent removals, running children, broken registrations, and retained data and aliases. |
| **A8j.3c Listing, help, diagnostics and documentation** | List healthy and broken registrations in ID order. Complete public help, lifecycle diagnostics and user-facing migration instructions. |
| **A8j.3d Independent lifecycle acceptance** | Install, list, invoke and remove an independently built package using the same `gev` binary under an isolated home with no AI provider. Verify AI and standalone `rrg` after removal and run the full cross-platform regression gate. |

| **A8j.4a Darwin investigation** | Verify exclusive rename, descriptor-relative access, process behavior and executable formats with focused native experiments. |
| **A8j.4b Darwin integration** | Extend the lifecycle and editor bindings to Apple Silicon and Intel macOS. Preserve V1 validation and lock boundaries and run branch-scoped native checks before independent verification. |
| **A8j.4c Integrated verification** | Merge A8j.3d and A8j.4a/4b into one baseline. Reuse the independent lifecycle script on every supported platform and the Darwin probes on macOS, run the full four-package regression gate on Windows, Linux, Apple Silicon and Intel macOS in CI, confirm the dependency boundaries, and record release footprints per platform. |

Use isolated test registries for the first two checkpoints. Ship the editor cutover with the public installer in A8j.3 so users can migrate at release. Run `cargo test --all` per package on Windows, Linux and macOS (Apple Silicon and Intel), keep both dependency checks green, and measure the release CLI footprint against the baseline. Pull and rebuild for manual terminal checks. Use the existing blocking fixture discipline for HTTP tests.

**A8j.1 local verification** · `gev-cli` passed 145 tests on Windows and 149 in Debian WSL. Both platforms passed the `gev-cli` and `gev-ai` resolved dependency checks. Test processes ran without the six proxy variables. The Windows release executable measured 5,563,904 B, up 167,424 B (3.1%) from the handoff baseline, with no new crates in the resolved dependency graph.

**A8j.2 local verification** · `gev-cli` passed 145 tests on Windows and 149 in Debian WSL. `gev-editor` passed 612 tests on each platform. The real Windows editor produced matching dumps when run directly, through `gev open`, and through `gev ext run`. Standalone Windows `rrg` and the CLI snapshot fallback were verified. In the Debian WSL pseudoterminal, direct and registered launches used the same isolated configuration, selected models, Env and Stored credentials, viewer state, and log settings. The Env case exercised an explicit loopback CONNECT proxy. Blocking fixtures recorded zero dropped connections. The terminal checks covered manual editing, first save, AI draft save and discard, and undo across a save. With inheritance restricted, the registered editor still edited local files and left the parent home’s state untouched. CLI tests verified that absent and broken editor registrations made no AI requests.

**A8j.3a local verification** · `cli_delegate` passed 16 tests on Windows and 18 in Debian WSL. A Windows smoke test rejected source and registry junctions and confirmed the published directory retained its protected DACL. Full regression verification belongs to A8j.3d.

**A8j.3b local verification** · `cli_delegate` passed 20 tests on Windows and 22 in Debian WSL. A targeted Windows unit test confirmed that a file held open after unregistration leaves cleanup staging and produces the post-unregistration diagnostic. The child stdin/stdout handshake exercises removal without a timing-dependent sleep.

**A8j.3c verification** · `gev-cli` passed 163 tests on Linux (88 unit + 75 integration, `cli_delegate` 27) and the dependency-boundary check; CI run 48256295805 passed the full four-package suite and both boundary checks on Windows and Ubuntu. Manual Windows verification remained the acceptance gate.

**A8j.3d verification** · An independently built package (`scripts/extensions/probe.rs`, bare `rustc`, no gev code) was installed, listed, invoked directly and through an alias, run under restricted and inherited environments, and removed and reinstalled against one unchanged `gev` binary under an isolated home, driven by the retained `scripts/extensions/a8j3d_verify.py` (53/53 checks on Linux, including AI-core and standalone-`rrg` verification after removal and the official editor migration in a second home). The multi-target editor manifest with a single platform binary was confirmed not to install, and the migration guide now documents single-target assembly; `launchable: yes` is documented as validation, not guaranteed execution, and alias precedence over question routing is documented explicitly. Full Linux regression: `rrg` 259, `gev-ai` 307, `gev-cli` 163, `gev-editor` 612, both dependency boundaries green. Windows evidence is CI (runs 48256295805 and 48265643346), not an independently executed local pass; the manual Windows gate is still outstanding.

**A8j.4a/4b verification** · Darwin mechanisms were probed natively on Apple Silicon and Intel (runs 48266575867 and 48266897806: exclusive rename, descriptor-relative access, Mach-O formats, quarantine/xattr behaviour; notes in `docs/ENGINEERING.md`). A8j.4b branch CI (run 48268635607) passed the `gev-cli` delegation suite on macOS 15 Apple Silicon (29), macOS 15 Intel (29), Linux (27) and Windows (25); both macOS jobs passed the native probe and the real `gev-editor` install, list, registered-versus-direct dump and removal smoke.

**A8j.4c verification** · A8j.3d and A8j.4a/4b were merged into one baseline on `development/a8j` (merge `a9eff58`). The independent lifecycle script now runs on every supported platform (Darwin targets added; its temp workdir is resolved to a physical path, as the macOS registry requires), and the single CI gate (`.github/workflows/test.yml`) runs the full four-package suite, both dependency-boundary checks, the lifecycle script and — on macOS — the Darwin probe and native editor verification, on Windows, Linux, Apple Silicon and Intel macOS. Integrated CI run 48278047604 passed all eight jobs: per-package counts `rrg` 259 everywhere, `gev-ai` 307/304/305 (Linux/Windows/macOS), `gev-cli` 163/159/163, `gev-editor` 612 everywhere; lifecycle 53/53 on all four platforms. The first integrated run (48275155548) caught two Windows harness defects in the script itself — the verbatim `\\?\` canonical data-path form and text-mode CRLF translation of the raw-stdin input — both fixed in the script; the product behaviour was correct in both cases. Release footprints per platform are recorded in `docs/CURRENT.md`. Historical branch runs (48256295805, 48265643346, 48266575867, 48266897806, 48268635607) are pre-integration evidence, not integrated-baseline verification.

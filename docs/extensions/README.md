# gev extensions — user guide

An extension is a local executable package registered with `gev`.
`gev` itself stays the lightweight core; extensions run as separate
processes, with their own argv, stdio and exit code, and never as
shell commands. The editor (`gev-editor`) is shipped and registered
this way; other local tools can be registered the same way.

The full lifecycle is four verbs (see also `gev ext --help`):

```sh
gev ext install <directory> [--inherit-env]
gev ext list
gev ext run <id> <command> [<arg> ...]
gev ext remove <id>
```

## The registry

Everything lives under the gev configuration directory
(`<home>/.config/gev`):

```text
extensions/
  .registry.lock          # advisory lock; not an extension
  <id>/package/extension.toml
  <id>/package/<declared executables and resources>
  <id>/.inherit-environment   # optional, see "Environment" below
extension-aliases/
  <alias>.toml            # your own shortcut to one command
extension-data/
  <id>/                   # the extension's persistent data
```

Only a directory whose name is a valid extension ID
(`[a-z][a-z0-9-]{0,63}`, with Windows device names excluded) is a
registration. Names beginning with `.` — the lock sidecar and the
private `.install-…` / `.remove-…` staging directories an
interrupted operation can leave behind — are not registrations and
are ignored by every verb.

A package directory you install from holds `extension.toml` plus
the files it declares:

```toml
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

`contract` is the host contract version (currently `1`), `version`
is the package's own release label, `executables` maps a Rust
target triple to the package-relative native executable for that
target, and each entry in `commands` is a command name mapped to
the fixed argv prefix prepended to your arguments. A multi-target
package ships every listed file; installing and running validate
the executable for *your* target and every declared resource. Supported
formats are Windows `.exe`, Linux ELF, and 64-bit macOS Mach-O.
A universal Mach-O may serve both `aarch64-apple-darwin` and
`x86_64-apple-darwin`. Linux and macOS executables require execute permission.
There is no interpreter fallback: a script or a malformed binary is
rejected, never handed to a shell.

## Install

```sh
gev ext install ./my-extension
gev ext install ./my-extension --inherit-env   # see below first
```

Install validates the manifest and every declared file, stages the
package privately, and publishes it under its ID in one step. It
never runs package code, never replaces an existing ID (remove the
old registration first), and leaves no registration behind when
validation fails. Only the manifest and the declared files are
copied — undeclared files in the source directory stay behind, and
an `.inherit-environment` file shipped inside a package is ignored:
inheritance can only be granted by you, at install time or by hand
(see below), never by the package itself.

On macOS, use physical paths for the source and home directory. For
example, use `/private/tmp` for a package under `/tmp`. Installation
preserves extended attributes such as quarantine on declared files.

## List and diagnose

```sh
$ gev ext list
example  version 1.0  contract 1  commands: hold, probe, read, stop  launchable: yes
gev-editor  version 0.1.0  contract 1  commands: new, open  launchable: yes
```

One line per registration, in ID order, on stdout:

- `version …` is the package's own version label from its manifest;
- `contract …` is the host contract version it declares;
- `commands: …` lists every command the package declares, in
  alphabetical order;
- `launchable: yes` means package validation passed — the same
  pre-spawn checks a launch performs: the manifest is valid and
  matches the directory ID, this target is supported, the
  executable is present and native, every declared resource is
  present, and any environment approval is well-formed. It is not
  a guarantee of successful execution: listing does not start the
  extension, so it cannot observe spawn failures (a missing shared
  library, for example), and the child can still fail or exit
  non-zero once running. On macOS the host preflight checks the
  Mach-O image's slices, and the OS validates the image fully when
  the extension starts. Listing also does not create the
  extension's data directory.

A damaged registration still appears, with the diagnostic a launch
would report, and is marked not launchable:

```text
alpha  version 1.0  contract 1  commands: hold, probe, read, stop  launchable: no (extension 'alpha' resource 'data/defaults.txt' is unavailable: …)
broken  launchable: no (extension 'broken' manifest: …)
```

`gev ext list` exits 0 after enumerating, broken entries included.
It exits 1 only when the registry itself cannot be enumerated (for
example when another gev process holds the registry lock, or when
`extensions` is not a readable directory) — that diagnostic goes to
stderr and nothing is printed. An absent or empty registry is an
empty list and exit 0.

Reading the common diagnostics:

| Diagnostic contains | Meaning | Remedy |
|---|---|---|
| `is not installed (expected …/extension.toml)` | No registration under that ID. | `gev ext list` to see what is registered; install the package. |
| `manifest:` followed by a parse or field error | The manifest is malformed, has an unknown field, an unsupported contract, or its ID does not match its directory. | Fix the package and reinstall it (remove first), or remove the damaged registration — removal works even when the manifest is damaged. |
| `does not support target` | The package ships no executable for this machine's target triple. | Obtain a package build that lists your target. |
| `executable is unavailable` / `executable is invalid` | The declared executable is missing, is a link, or is not a native executable for this platform (on Linux, it also needs execute permission). | Reinstall from a complete, intact package. |
| `resource '…' is unavailable` | A declared resource file is missing or unsafe (a link, for example). | Reinstall from a complete package. |
| `invalid environment approval` | The `.inherit-environment` file beside `package/` does not contain exactly `inherit` plus a newline. | Fix its contents, or delete it to return to the restricted environment. |
| `extension registry lock` / `another gev process` | Another install, remove or launch holds the registry lock. | Wait for that operation to finish and retry. |

## Run

```sh
gev ext run example-count lines notes.txt
gev <alias> [<arg> ...]          # if you registered an alias
gev open <path>                   # the editor binding, see "Migration"
```

Everything after the command name belongs to the child, including
flags and a literal `--`. The child inherits your working directory
and stdio, and its exit code becomes gev's. On first run the host
creates `extension-data/<id>/` and passes its absolute path to the
child as `GEV_EXTENSION_DATA_DIR`; that directory is the
extension's place for persistent data.

An alias is a file you write yourself at
`extension-aliases/<alias>.toml` containing exactly an `id` and a
`command`:

```toml
id = "example-count"
command = "lines"
```

With that file, `gev count notes.txt` runs the extension's `lines`
command on `notes.txt`. A registered alias takes precedence over
ordinary question routing: once `count.toml` exists, `gev count …`
dispatches to the extension instead of starting an AI question
with the word "count", and every following argument belongs to
the child. Only the built-in routes (`open`, `new`, `model`,
`ext`, sole `-h`/`--help`/`--version`) win over an alias file of
the same name, and leading ask/generation flags (`--log`,
`--file`, `--provider`, `--model`, `-c`) select the AI grammar
without an alias lookup. A stale or broken alias fails with a
diagnostic and exit 1 — it never falls through to the AI ask
route.

## Environment and trust

By default an extension starts with an **empty environment** plus
`GEV_EXTENSION_DATA_DIR`. That is deliberate: your shell environment
can contain API keys and other secrets, and the host never resolves
keys or credential-store handles on an extension's behalf.

If an extension genuinely needs your ambient environment (the
editor does, for provider environment variables and proxy
settings), grant it explicitly, either at install time:

```sh
gev ext install <directory> --inherit-env
```

or by writing a file containing `inherit` followed by a newline to
`extensions/<id>/.inherit-environment` (beside `package/`, never
inside it).

Treat that grant seriously. An extension runs with **your**
privileges: it can read any file your account can read, and an
inherited environment can contain secrets. Environment filtering
is not a sandbox. Only install packages from sources you trust,
and only grant inheritance when the extension needs it. An ID
conveys no publisher authenticity — gev does not sign or verify
publishers.

## Remove

```sh
gev ext remove <id>
```

Removal works even when the package's manifest is damaged. It
unregisters the ID first (under the registry lock), then deletes
the managed package copy and its `.inherit-environment` grant. If
deletion fails after unregistration — on Windows, a running child
can hold files open — the diagnostic names the leftover staging
directory, the registration stays removed, and you can delete that
directory by hand once the child exits.

Removal deliberately leaves these in place:

- `extension-data/<id>/` — reinstalling later picks the data up
  again;
- any alias files pointing at the ID (they will report the
  extension as not installed until you delete or repoint them);
- your shared gev configuration (`ai.toml`, `state.toml`,
  credentials);
- the source package directory you installed from.

## Migration: the editor as an extension

Before A8j, `gev open` / `gev new` found `gev-editor` beside the
`gev` binary or on PATH (the fixed Lite/Full shapes). That
discovery is gone: the editor is now an ordinary registration, and
a missing or broken registration fails with a registry diagnostic
instead of falling back to a sibling or PATH copy. `rrg` is
unaffected — it is still distributed separately and still found
sibling-first, then on PATH, for structural retrieval.

To migrate an existing setup:

1. Build (or obtain) all three binaries as usual; a full build
   places `gev`, `gev-editor` and `rrg` side by side in
   `target/release/`.
2. Assemble the editor package directory for your platform. The
   repository manifest, [`tui/extension.toml`](../../tui/extension.toml),
   is a **multi-target** manifest: it declares the Windows
   (`x86_64-pc-windows-msvc = "gev-editor.exe"`), Linux
   (`x86_64-unknown-linux-gnu = "gev-editor"`) and both macOS
   (`aarch64-apple-darwin` and `x86_64-apple-darwin`, both named
   `gev-editor-macos`) executables, and install copies and
   validates every declared file — so that manifest only installs
   from a folder containing *every* declared binary. If you have
   just your platform's binary, make a **single-target** copy
   instead: copy `tui/extension.toml` into the package folder,
   delete the `[executables]` lines for the other platforms, and
   place your binary beside it under the exact name the remaining
   line declares. On Linux the manifest is:

   ```toml
   contract = 1
   id = "gev-editor"
   version = "0.1.0"

   [executables]
   x86_64-unknown-linux-gnu = "gev-editor"

   [commands]
   new = ["new"]
   open = []
   ```

   On Windows, keep the `x86_64-pc-windows-msvc = "gev-editor.exe"`
   line instead and place `gev-editor.exe` beside the manifest.
   On macOS, keep one of the two `*-apple-darwin` lines (both name
   the binary `gev-editor-macos`; a universal binary can serve
   either) and place `gev-editor-macos` beside the manifest. Use
   physical paths on macOS — for example, assemble under
   `/private/tmp`, not the `/tmp` symlink.
3. Register it, granting the ambient environment the editor needs
   for provider variables and proxy settings:

   ```sh
   gev ext install <editor-package-directory> --inherit-env
   ```

4. Verify the registration before relying on it:

   ```sh
   gev ext list        # expect: gev-editor … launchable: yes
   gev open <path>     # opens in the registered editor
   ```

5. A sibling `gev-editor` copy left next to `gev` is no longer
   consulted by `gev open` / `gev new`; you can delete it or keep
   running it directly as `gev-editor`, which is unchanged and does
   not depend on the registration.

The same three steps — assemble a package directory, `gev ext
install`, verify with `gev ext list` — migrate any pre-A8j
companion you ran beside `gev`: give it a manifest (contract `1`),
install it, and invoke it with `gev ext run` or an alias.

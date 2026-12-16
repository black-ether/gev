/// The supported `--shell` names, spelled as the
/// usage error lists them.
pub(super) const SUPPORTED_SHELLS: &str = "powershell, pwsh, cmd, bash, sh, zsh, fish";

/// A shell dialect the command prompt can target.
/// Windows PowerShell 5.1 and PowerShell 7 are
/// distinct dialects (Jojo's shell ruling): their
/// syntax genuinely differs (`&&` chaining parses
/// in 7 and not in 5.1), so neither detection nor
/// `--shell` may blur them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ShellDialect {
    PowerShell51,
    PowerShell7,
    Cmd,
    Bash,
    Sh,
    Zsh,
    Fish,
}

impl ShellDialect {
    /// The dialect's name as the generation
    /// prompt and the progress line speak it.
    /// Family-level, never an invented minor
    /// version: the exact version is not
    /// env-reliable, so the prompt names the
    /// dialect that decides the syntax.
pub(super)     fn prompt_name(self) -> &'static str {
        match self {
            ShellDialect::PowerShell51 => "Windows PowerShell 5.1",
            ShellDialect::PowerShell7 => "PowerShell 7",
            ShellDialect::Cmd => "cmd",
            ShellDialect::Bash => "bash",
            ShellDialect::Sh => "sh",
            ShellDialect::Zsh => "zsh",
            ShellDialect::Fish => "fish",
        }
    }

    /// The family whose broadly-compatible syntax
    /// the prompt asks for when the dialect rests
    /// on the fallback rather than evidence.
    fn family_name(self) -> &'static str {
        match self {
            ShellDialect::PowerShell51 | ShellDialect::PowerShell7 => "PowerShell",
            ShellDialect::Cmd => "cmd",
            ShellDialect::Bash => "bash",
            ShellDialect::Sh => "POSIX sh",
            ShellDialect::Zsh => "zsh",
            ShellDialect::Fish => "fish",
        }
    }
}

/// How the invocation's shell was chosen: an
/// explicit `--shell` always wins; a recognised
/// immediate parent process names it next; then
/// detection reads environment evidence; the
/// fallback is the platform family with no
/// evidence behind it, and is named as a
/// fallback wherever the choice is shown. Each
/// basis is distinguishable wherever the choice
/// is reported (the progress line), so a wrong
/// answer is always visible as what it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ShellBasis {
    Explicit,
    Parent,
    Detected,
    Fallback,
}

/// Parse a `--shell` name. `powershell` is the
/// 5.1 dialect and `pwsh` is the 7 dialect —
/// the distinction is the ruling's whole point.
pub(super) fn parse_shell_dialect(name: &str) -> Option<ShellDialect> {
    match name {
        "powershell" => Some(ShellDialect::PowerShell51),
        "pwsh" => Some(ShellDialect::PowerShell7),
        "cmd" => Some(ShellDialect::Cmd),
        "bash" => Some(ShellDialect::Bash),
        "sh" => Some(ShellDialect::Sh),
        "zsh" => Some(ShellDialect::Zsh),
        "fish" => Some(ShellDialect::Fish),
        _ => None,
    }
}

/// Detect the shell from environment evidence —
/// env inspection only: no process-tree walking,
/// no spawning a shell to ask it. The shell is
/// never inferred from the OS alone; `windows`
/// only decides WHICH evidence to read.
///
/// Windows: `PSModulePath` is set by the
/// PowerShell host that launched this process,
/// and its entries carry the dialect's footprint
/// — a `PowerShell\7` component or the per-user
/// `PowerShell\Modules` layout is pwsh 7; a
/// `WindowsPowerShell` component is 5.1. (The
/// per-user check keys on `\powershell\modules`
/// with its leading separator: the 5.1 path's
/// `WindowsPowerShell\Modules` contains the
/// substring `powershell\modules` but never
/// `\powershell\modules`.) Neither footprint →
/// `COMSPEC` names cmd. No evidence at all → the
/// family fallback (Windows PowerShell 5.1),
/// reported as a fallback.
///
/// Unix: the `$SHELL` basename, for the named
/// shells; anything else (or nothing) → the sh
/// fallback, reported as a fallback.
pub(super) fn detect_shell(
    get: &dyn Fn(&str) -> Option<String>,
    windows: bool,
) -> (ShellDialect, ShellBasis) {
    if windows {
        if let Some(modules) = get("PSModulePath") {
            let entries: Vec<String> = modules
                .split(';')
                .map(|e| e.to_lowercase().replace('/', "\\"))
                .collect();
            if entries
                .iter()
                .any(|e| e.contains("powershell\\7") || e.contains("\\powershell\\modules"))
            {
                return (ShellDialect::PowerShell7, ShellBasis::Detected);
            }
            if entries.iter().any(|e| e.contains("windowspowershell")) {
                return (ShellDialect::PowerShell51, ShellBasis::Detected);
            }
        }
        if get("COMSPEC").is_some() {
            return (ShellDialect::Cmd, ShellBasis::Detected);
        }
        (ShellDialect::PowerShell51, ShellBasis::Fallback)
    } else {
        if let Some(shell) = get("SHELL") {
            let base = shell.rsplit('/').next().unwrap_or("");
            let dialect = match base {
                "bash" => Some(ShellDialect::Bash),
                "zsh" => Some(ShellDialect::Zsh),
                "fish" => Some(ShellDialect::Fish),
                "sh" => Some(ShellDialect::Sh),
                _ => None,
            };
            if let Some(dialect) = dialect {
                return (dialect, ShellBasis::Detected);
            }
        }
        (ShellDialect::Sh, ShellBasis::Fallback)
    }
}

/// An environment read for detection, in the
/// shape `detect_shell` consumes.
pub(super) fn env_string(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Map an executable file name to the shell
/// dialect it names, for the parent-process
/// layer. The name is normalised — any directory
/// part dropped, lowercased, one `.exe` suffix
/// stripped — and matched against the recognised
/// shells. Anything else (terminal hosts, IDEs,
/// other tools, init) is unrecognised: None, and
/// the layer stays silent.
pub(super) fn shell_dialect_for_parent_name(name: &str) -> Option<ShellDialect> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let lowered = base.to_lowercase();
    let base = lowered.strip_suffix(".exe").unwrap_or(&lowered);
    match base {
        "pwsh" => Some(ShellDialect::PowerShell7),
        "powershell" => Some(ShellDialect::PowerShell51),
        "bash" => Some(ShellDialect::Bash),
        "cmd" => Some(ShellDialect::Cmd),
        "zsh" => Some(ShellDialect::Zsh),
        "fish" => Some(ShellDialect::Fish),
        // Debian's /bin/sh resolves to the dash
        // binary, so the exe name is dash, not sh.
        "sh" | "dash" => Some(ShellDialect::Sh),
        _ => None,
    }
}

/// Map a parent chain — the immediate parent's
/// exe name first, then its parent's — to the
/// shell dialect the chain names. The immediate
/// parent decides, with ONE exception: a cmd
/// parent may only be the host of a `.cmd`
/// launcher (the managed installs' `gev-dev.cmd`
/// is one), in which case the shell that invoked
/// the launcher is the next process up, and a
/// recognised shell there wins over cmd. A cmd
/// parent whose own parent is unrecognised (an
/// interactive cmd under Explorer or a terminal)
/// or another cmd stays cmd — the walk is one
/// step, for cmd only, and never continues past
/// the step it took.
pub(super) fn shell_dialect_for_parent_chain(names: &[String]) -> Option<ShellDialect> {
    let first = shell_dialect_for_parent_name(names.first()?)?;
    if first != ShellDialect::Cmd {
        return Some(first);
    }
    match names.get(1) {
        Some(name) => shell_dialect_for_parent_name(name).or(Some(ShellDialect::Cmd)),
        None => Some(ShellDialect::Cmd),
    }
}

/// The shell named by the parent process, when
/// that parent is a recognised shell. Layer 2
/// of the `-c` shell precedence (Jojo's
/// approval, 2026-12-08): explicit `--shell`,
/// then the parent, then env detection, then
/// the platform fallback. The parent is
/// inspected, not walked — with the single
/// cmd-host exception in
/// `shell_dialect_for_parent_chain` (Jojo's
/// approval, 2026-12-11, for the launcher-shim
/// finding): a cmd parent steps once to its own
/// parent, because the managed installs launch
/// gev through a `.cmd` shim that interposes
/// cmd.exe between the user's shell and gev.
/// Every failure (parent gone, snapshot or read
/// failure, no permission, unrecognised name) is
/// None and the env layer decides instead;
/// detection can never make `-c` fail.
pub(super) fn parent_shell() -> Option<ShellDialect> {
    shell_dialect_for_parent_chain(&parent_exe_names())
}

/// The parent chain's executable file names —
/// the immediate parent first, then its parent —
/// as many as can be determined (0–2 entries).
///
/// Windows: ONE ToolHelp snapshot — every
/// entry's pid, parent pid and name from the
/// same point-in-time view, so no second lookup
/// can race a reused pid; no handle to any
/// process is opened (a protected process's
/// name is still readable from the snapshot).
/// Linux: std-only /proc. Everywhere else —
/// macOS included, by Jojo's ruling (env
/// detection only there until a native route is
/// verified): an empty chain.
#[cfg(windows)]
fn parent_exe_names() -> Vec<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let result = (|| {
            let me = std::process::id();
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut procs: Vec<(u32, u32, String)> = Vec::new();
            if Process32FirstW(snapshot, &mut entry) != 0 {
                loop {
                    procs.push((
                        entry.th32ProcessID,
                        entry.th32ParentProcessID,
                        wide_exe_name(&entry.szExeFile),
                    ));
                    if Process32NextW(snapshot, &mut entry) == 0 {
                        break;
                    }
                }
            }
            // Resolved AFTER the pass, not matched
            // on the fly: an entry normally
            // precedes its children in the
            // snapshot (it was created first), so
            // the chain is followed once every pid
            // is known. A process that has already
            // exited is simply absent and ends the
            // chain there.
            let mut chain = Vec::new();
            let mut at = procs.iter().find(|(pid, _, _)| *pid == me);
            for _ in 0..2 {
                let Some((_, parent_pid, _)) = at else {
                    break;
                };
                let Some(parent) = procs.iter().find(|(pid, _, _)| pid == parent_pid) else {
                    break;
                };
                chain.push(parent.2.clone());
                at = Some(parent);
            }
            chain
        })();
        CloseHandle(snapshot);
        result
    }
}

/// `szExeFile` is a fixed [u16; 260] buffer,
/// NUL-terminated.
#[cfg(windows)]
fn wide_exe_name(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// A process's parent pid from its /proc stat.
/// The comm field is parenthesised and may
/// contain spaces or parens, so the fields
/// after the LAST ')' are the safe parse:
/// state, then ppid.
#[cfg(target_os = "linux")]
fn proc_parent_pid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = stat.rsplit(')').next()?;
    let mut fields = after.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse().ok()
}

#[cfg(target_os = "linux")]
fn parent_exe_names() -> Vec<String> {
    // read_link fails when a process is gone or
    // not ours to inspect — either ends the
    // chain there (fall through), by design.
    let mut chain = Vec::new();
    let mut at = std::process::id();
    for _ in 0..2 {
        let Some(ppid) = proc_parent_pid(at) else {
            break;
        };
        let Ok(target) = std::fs::read_link(format!("/proc/{ppid}/exe")) else {
            break;
        };
        let Some(name) = target.file_name() else {
            break;
        };
        chain.push(name.to_string_lossy().into_owned());
        at = ppid;
    }
    chain
}

#[cfg(not(any(windows, target_os = "linux")))]
fn parent_exe_names() -> Vec<String> {
    Vec::new()
}

/// The `-c` shell precedence, composed over its
/// evidence sources (Jojo's approval,
/// 2026-12-08): an explicit `--shell` always
/// wins; a recognised immediate parent names the
/// shell next — the process that actually
/// launched gev, which environment inheritance
/// can misdescribe in BOTH nesting directions
/// (pwsh→bash inherits the pwsh footprint;
/// bash→pwsh inherits $SHELL); env detection
/// follows; the platform fallback is
/// `detect_shell`'s own last resort.
pub(super) fn resolve_command_shell(
    explicit: Option<ShellDialect>,
    parent: Option<ShellDialect>,
    get: &dyn Fn(&str) -> Option<String>,
    windows: bool,
) -> (ShellDialect, ShellBasis) {
    if let Some(dialect) = explicit {
        return (dialect, ShellBasis::Explicit);
    }
    if let Some(dialect) = parent {
        return (dialect, ShellBasis::Parent);
    }
    detect_shell(get, windows)
}

/// The CLI's command-generation system prompt —
/// its own constant, separate from the blank ask
/// prompt and from the editor's prompts. It names
/// the target dialect; on the fallback basis it
/// additionally asks for the family's
/// broadly-compatible syntax, since no exact
/// dialect was established.
pub(super) fn command_system_prompt(dialect: ShellDialect, basis: ShellBasis) -> String {
    let name = dialect.prompt_name();
    let mut prompt = format!(
        "You are a shell command generator. The user's shell is {name}. \
         Reply with exactly one command, in {name} syntax, that does what \
         the instruction asks. Output the command and nothing else: no \
         Markdown code fences, no explanation, no comments, nothing \
         before or after the command."
    );
    if basis == ShellBasis::Fallback {
        prompt.push_str(&format!(
            " The exact shell could not be determined, so use broadly \
             compatible {} syntax and avoid version-specific features.",
            dialect.family_name()
        ));
    }
    prompt
}

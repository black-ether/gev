//! Windows shell resolution, prepared-request transport and execution.
//!
//! This module is the Windows counterpart of `unix_shell.rs`: it sits
//! between the pinned SE1 request contract and the accepted SE2b.1 Windows
//! supervisor. It resolves a supported Windows shell against a supplied
//! environment (never the process environment), builds the complete
//! explicit UTF-16 environment block and command line, validates the
//! actual transport representation before any custody reservation or
//! native acquisition, and translates a [`PreparedExecRequest`] into a
//! fresh process specification.
//!
//! Resolution is explicit supported selection first, then verified native
//! Git Bash (known Git for Windows installation roots and verified PATH
//! candidates), then PowerShell 7 (`pwsh.exe` on PATH). WSL launchers
//! (`System32`, `Sysnative`, `WindowsApps`) are excluded, arbitrary
//! `bash.exe` is never treated as native Git Bash, explicit `sh` and
//! unsupported shells are refused, and PowerShell 5.1 is refused with the
//! deferred generation-only carve-out. Discovery fallback happens only
//! while resolving; a failed command never retries another shell.
//!
//! Git Bash uses a fixed constant runner passed as `-c`; command text is
//! carried only in `GEV_INTERNAL_SHELL_COMMAND`, injected after preparation
//! policy, removed from the shell environment before the command source is
//! evaluated, and absent from the user command's environment. This avoids
//! the Git Bash/MSYS argv truncation boundary (observed around 8 KiB) and
//! adds no script file or second shell layer. The launcher derives
//! MSYSTEM, EXEPATH, HOME (unless prepared) and Git's PATH prefix
//! after the explicit environment is installed. PowerShell 7 uses
//! `-NoLogo -NoProfile -NonInteractive -EncodedCommand` with UTF-16LE
//! Base64 source; `-ExecutionPolicy Bypass` is never used.
//!
//! Transport capacity is validated against the exact UTF-16 command line
//! (including terminator) and environment block (including terminators)
//! before acquisition. Overlong requests are rejected naming the
//! applicable limit, with no truncation, script-file fallback or retry.
//! Existing console creation behaviour is intentionally unchanged.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use super::super::custody::{ResourceState, ResourceStatus};
use super::super::{
    build_child_environment, collector::BoundedCollector, env_names_equal, CleanupStatus,
    CustodyId, CustodyReport, DispatchId, ExecControl, ExecDialect, ExecOutcome, ExecResult,
    ExecutionSink, OutputExcerpt, OutputSnapshot, PreparedExecRequest, ResolvedShell,
    ShellExecutor, ShutdownOutcome, MAX_SHELL_TIMEOUT_S,
};
use super::{execute_with_output, WindowsOwnershipRegistry, WindowsProcessSpec};

/// The reserved private environment variable used only for Git Bash command
/// transport. Preparation removes it from host source/additions; transport
/// removes any prepared value and injects the actual command after policy.
pub(crate) const GIT_BASH_COMMAND_ENV: &str = "GEV_INTERNAL_SHELL_COMMAND";

/// The fixed Git Bash runner. It reads the command into a shell variable,
/// removes the exported private variable before evaluating user source, and
/// makes `eval` its final statement so the evaluated status is the shell's
/// exit status with no post-evaluation runner statement to shadow. Command
/// text never appears in argv.
pub(crate) const GIT_BASH_RUNNER: &str = concat!(
    "__gev_internal_command=$GEV_INTERNAL_SHELL_COMMAND; ",
    "unset GEV_INTERNAL_SHELL_COMMAND; ",
    "eval -- \"$__gev_internal_command\""
);

/// Windows `CreateProcessW` command-line ceiling, counted in UTF-16 code
/// units including the terminating NUL. PowerShell's Base64 expansion
/// leaves roughly 12k UTF-16 source units, depending on executable path.
pub const WINDOWS_COMMAND_LINE_MAX_UTF16: usize = 32_767;

/// Documented Windows `CreateProcessW` environment-block ceiling, counted in
/// UTF-16 code units including the final double NUL. This is a conservative
/// transport capacity distinct from the 128 KiB proposal-source ceiling.
/// Git Bash source must fit the space remaining after the prepared
/// environment, private variable name, separator and terminators.
pub const WINDOWS_ENV_BLOCK_MAX_UTF16: usize = 32_767;

/// How the shell was selected for Windows resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellSelection<'a> {
    /// No explicit selection: verified native Git Bash preferred, then
    /// PowerShell 7.
    Auto,
    /// Explicit dialect name or absolute executable path. Honoured exactly
    /// or refused; never substituted.
    Explicit(&'a str),
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().collect()
}

fn is_well_formed_utf16(units: &[u16]) -> bool {
    char::decode_utf16(units.iter().copied()).all(|decoded| decoded.is_ok())
}

fn file_name_lower(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
}

fn path_component_eq(component: &OsStr, expected: &str) -> bool {
    component.to_string_lossy().eq_ignore_ascii_case(expected)
}

/// WSL launcher locations excluded from both automatic and explicit native
/// Git Bash selection (A6/blueprint §5).
fn is_wsl_launcher_path(path: &Path) -> bool {
    path.components().any(|component| match component {
        std::path::Component::Normal(name) => {
            path_component_eq(name, "System32")
                || path_component_eq(name, "Sysnative")
                || path_component_eq(name, "WindowsApps")
        }
        _ => false,
    })
}

/// Minimal native-executable check used by resolution: a regular file with
/// a DOS/PE `MZ` header. This rejects arbitrary text/script files named
/// `bash.exe`/`pwsh.exe` without executing a discovery probe.
fn is_pe_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 2];
    file.read_exact(&mut magic).is_ok() && &magic == b"MZ"
}

/// Whether `root` has the Git for Windows installation layout that proves a
/// `bin\bash.exe` candidate is the proper native launcher: the launcher,
/// Git's shell path (`usr\bin\bash.exe`) and `cmd\git.exe` are all native
/// files under the same root.
fn git_root_layout_valid(root: &Path) -> bool {
    root.is_absolute()
        && !is_wsl_launcher_path(root)
        && is_pe_executable(&root.join("bin").join("bash.exe"))
        && is_pe_executable(&root.join("usr").join("bin").join("bash.exe"))
        && is_pe_executable(&root.join("cmd").join("git.exe"))
}

/// Verify a candidate path is the proper Git Bash launcher
/// (`<root>\bin\bash.exe`) inside a valid Git for Windows layout. Raw
/// `usr\bin\bash.exe` is Git's shell path used as layout evidence, not the
/// launcher selected for transport.
fn verified_git_bash_launcher(path: &Path) -> bool {
    if !path.is_absolute()
        || is_wsl_launcher_path(path)
        || !is_pe_executable(path)
        || file_name_lower(path).as_deref() != Some("bash.exe")
    {
        return false;
    }
    let Some(bin_dir) = path.parent() else {
        return false;
    };
    if !bin_dir
        .file_name()
        .is_some_and(|name| path_component_eq(name, "bin"))
    {
        return false;
    }
    let Some(root) = bin_dir.parent() else {
        return false;
    };
    git_root_layout_valid(root)
}

fn env_value<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    env.iter()
        .find(|(key, _)| env_names_equal(key, OsStr::new(name)))
        .map(|(_, value)| value.as_os_str())
}

/// Split a Windows PATH value on `;`, trimming surrounding quotes and
/// skipping empty, relative, NUL-containing or non-absolute entries.
fn split_windows_path(path_env: Option<&OsStr>) -> Vec<PathBuf> {
    let Some(path_env) = path_env else {
        return Vec::new();
    };
    let units = wide(path_env);
    let mut entries = Vec::new();
    let mut start = 0usize;
    for index in 0..=units.len() {
        if index != units.len() && units[index] != b';' as u16 {
            continue;
        }
        let mut segment = &units[start..index];
        while segment.first() == Some(&(b'"' as u16)) {
            segment = &segment[1..];
        }
        while segment.last() == Some(&(b'"' as u16)) {
            segment = &segment[..segment.len() - 1];
        }
        if !segment.is_empty() && !segment.contains(&0) {
            let candidate = PathBuf::from(OsString::from_wide(segment));
            if candidate.is_absolute() {
                entries.push(candidate);
            }
        }
        start = index + 1;
    }
    entries
}

fn path_has_name(path: &Path, expected: &str) -> bool {
    path.file_name()
        .is_some_and(|name| path_component_eq(name, expected))
}

/// Find verified Git Bash via PATH ordering first, then known Git for
/// Windows installation roots supplied by the environment. Never reads the
/// process environment.
fn find_git_bash(env: &[(OsString, OsString)]) -> Option<PathBuf> {
    let path = env_value(env, "PATH");
    for directory in split_windows_path(path) {
        let candidate = directory.join("bash.exe");
        if verified_git_bash_launcher(&candidate) {
            return Some(candidate);
        }
        // A PATH entry can name Git's cmd/bin directory (typical Git for
        // Windows PATH setup). Derive the proper launcher only from a
        // verified layout rooted at that installation.
        let git_candidate = directory.join("git.exe");
        if (path_has_name(&directory, "cmd") || path_has_name(&directory, "bin"))
            && is_pe_executable(&git_candidate)
        {
            if let Some(root) = directory.parent() {
                if git_root_layout_valid(root) {
                    let launcher = root.join("bin").join("bash.exe");
                    if verified_git_bash_launcher(&launcher) {
                        return Some(launcher);
                    }
                }
            }
        }
    }
    for (name, subdir) in [
        ("ProgramFiles", Some("Git")),
        ("ProgramFiles(x86)", Some("Git")),
        ("ProgramW6432", Some("Git")),
        ("LOCALAPPDATA", Some("Programs")),
    ] {
        let Some(base) = env_value(env, name) else {
            continue;
        };
        let base = PathBuf::from(base);
        if !base.is_absolute() {
            continue;
        }
        let root = match subdir {
            Some("Programs") => base.join("Programs").join("Git"),
            Some(dir) => base.join(dir),
            None => base,
        };
        let launcher = root.join("bin").join("bash.exe");
        if verified_git_bash_launcher(&launcher) {
            return Some(launcher);
        }
    }
    None
}

/// Check the version resource without executing a discovery probe. This
/// rejects accidentally renamed binaries, including Windows PowerShell
/// 5.1 (generation only). Metadata is not a proof of authenticity.
fn verified_pwsh(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
    };

    if !path_has_name(path, "pwsh.exe") || !is_pe_executable(path) {
        return false;
    }
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: absolute, terminated path. The DWORD-aligned buffer lives
    // through all queries and holds at least the advertised byte count.
    let size = unsafe { GetFileVersionInfoSizeW(name.as_ptr(), std::ptr::null_mut()) };
    if size == 0 {
        return false;
    }
    let mut data = vec![0u32; (size as usize).div_ceil(4)];
    if unsafe { GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return false;
    }
    let query = |key: &str| {
        let key: Vec<_> = key.encode_utf16().chain([0]).collect();
        let mut ptr = std::ptr::null_mut();
        let mut len = 0;
        // SAFETY: valid version block, terminated key and writable outputs.
        let ok = unsafe { VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut ptr, &mut len) };
        (ok != 0 && !ptr.is_null()).then_some((ptr, len as usize))
    };
    let Some((fixed, bytes)) = query("\\") else {
        return false;
    };
    if bytes < std::mem::size_of::<VS_FIXEDFILEINFO>() {
        return false;
    }
    // SAFETY: the root query returned a full fixed version record.
    let info = unsafe { fixed.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    if info.dwSignature != 0xfeef04bd || info.dwProductVersionMS >> 16 != 7 {
        return false;
    }
    let Some((translations, bytes)) = query(r"\VarFileInfo\Translation") else {
        return false;
    };
    if bytes < 4 {
        return false;
    }
    // SAFETY: read the first language/code-page pair (two WORDs).
    let [lang, page] = unsafe { translations.cast::<[u16; 2]>().read_unaligned() };
    let key = format!(r"\StringFileInfo\{lang:04x}{page:04x}\ProductName");
    let Some((product, units)) = query(&key) else {
        return false;
    };
    // SAFETY: string queries return UTF-16 code units including the NUL.
    units == 11
        && unsafe { product.cast::<[u16; 11]>().read_unaligned() }
            .into_iter()
            .eq("PowerShell\0".encode_utf16())
}

fn find_pwsh(env: &[(OsString, OsString)]) -> Option<PathBuf> {
    let path = env_value(env, "PATH");
    for directory in split_windows_path(path) {
        let candidate = directory.join("pwsh.exe");
        if verified_pwsh(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn powershell_5_1_refusal() -> String {
    "explicit PowerShell 5.1 execution selection is refused: PowerShell 5.1 is a deferred, \
     generation-only carve-out and is never silently substituted with PowerShell 7"
        .to_string()
}

fn explicit_sh_refusal() -> String {
    "explicit shell selection 'sh' is refused on Windows: sh is not a supported Windows \
     execution dialect in V1 (use verified native Git Bash or PowerShell 7); refusing rather \
     than substituting"
        .to_string()
}

fn wsl_refusal(selection: &str) -> String {
    format!(
        "explicit shell selection '{selection}' is a WSL bash launcher, which is unsupported \
         in V1; refusing rather than substituting"
    )
}

fn unsupported_explicit(name: &str) -> String {
    format!(
        "explicit shell selection '{name}' is not a supported Windows execution dialect \
         (supported: verified native Git Bash/bash and PowerShell 7/pwsh; explicit sh and \
         PowerShell 5.1 are refused); refusing rather than substituting"
    )
}

fn is_powershell_5_1_name(name: &str) -> bool {
    matches!(
        name,
        "powershell"
            | "powershell.exe"
            | "powershell5"
            | "powershell5.1"
            | "powershell51"
            | "powershell-5.1"
            | "windows-powershell"
    )
}

fn resolve_git_bash_explicit_path(path: &Path, raw: &str) -> Result<ResolvedShell, String> {
    if is_wsl_launcher_path(path) {
        return Err(wsl_refusal(raw));
    }
    match file_name_lower(path).as_deref() {
        Some("sh") | Some("sh.exe") => return Err(explicit_sh_refusal()),
        Some(name) if is_powershell_5_1_name(name) => return Err(powershell_5_1_refusal()),
        Some("bash") | Some("bash.exe") => {}
        Some(_) => return Err(unsupported_explicit(raw)),
        None => {
            return Err(format!(
                "explicit shell path '{raw}' has no file name; refusing"
            ))
        }
    }
    if !verified_git_bash_launcher(path) {
        return Err(format!(
            "explicit shell executable '{raw}' is not a verified native Git Bash launcher; \
             refusing rather than substituting"
        ));
    }
    Ok(ResolvedShell {
        dialect: ExecDialect::Bash,
        executable: path.to_path_buf(),
    })
}

fn resolve_pwsh_explicit_path(path: &Path, raw: &str) -> Result<ResolvedShell, String> {
    match file_name_lower(path).as_deref() {
        Some("sh") | Some("sh.exe") => return Err(explicit_sh_refusal()),
        Some(name) if is_powershell_5_1_name(name) => return Err(powershell_5_1_refusal()),
        Some("pwsh") | Some("pwsh.exe") => {}
        Some(_) => return Err(unsupported_explicit(raw)),
        None => {
            return Err(format!(
                "explicit shell path '{raw}' has no file name; refusing"
            ))
        }
    }
    if !verified_pwsh(path) {
        return Err(format!(
            "explicit shell executable '{raw}' is not verified PowerShell 7; \
             refusing rather than substituting"
        ));
    }
    Ok(ResolvedShell {
        dialect: ExecDialect::PowerShell7,
        executable: path.to_path_buf(),
    })
}

/// Resolve a Windows shell selection against the supplied environment into
/// the pinned [`ResolvedShell`]. Explicit supported selections are honoured
/// exactly or refused; automatic discovery checks verified native Git Bash
/// first, then PowerShell 7.
pub fn resolve_windows_shell(
    selection: ShellSelection<'_>,
    env: &[(OsString, OsString)],
) -> Result<ResolvedShell, String> {
    match selection {
        ShellSelection::Explicit(raw) => {
            if raw.is_empty() {
                return Err("explicit shell selection is empty; refusing".to_string());
            }
            if raw.contains('\0') {
                return Err("explicit shell selection contains NUL; refusing".to_string());
            }
            let path = Path::new(raw);
            if path.is_absolute() {
                let lower = file_name_lower(path);
                return match lower.as_deref() {
                    Some("sh") | Some("sh.exe") => Err(explicit_sh_refusal()),
                    Some(name) if is_powershell_5_1_name(name) => Err(powershell_5_1_refusal()),
                    Some("pwsh") | Some("pwsh.exe") => resolve_pwsh_explicit_path(path, raw),
                    Some("bash") | Some("bash.exe") | None => {
                        resolve_git_bash_explicit_path(path, raw)
                    }
                    Some(_) => Err(unsupported_explicit(raw)),
                };
            }
            if raw.contains('/') || raw.contains('\\') || raw.contains(':') {
                return Err(format!(
                    "explicit shell path '{raw}' is not absolute; refusing a \
                     working-directory-dependent resolution"
                ));
            }
            let name = raw.to_ascii_lowercase();
            match name.as_str() {
                "bash" | "bash.exe" | "git-bash" | "gitbash" => {
                    let executable = find_git_bash(env).ok_or_else(|| {
                        format!(
                            "explicit shell selection '{raw}' did not resolve to a verified \
                             native Git Bash launcher; refusing rather than substituting"
                        )
                    })?;
                    Ok(ResolvedShell {
                        dialect: ExecDialect::Bash,
                        executable,
                    })
                }
                "pwsh" | "pwsh.exe" | "powershell7" | "powershell-7" => {
                    let executable = find_pwsh(env).ok_or_else(|| {
                        format!(
                            "explicit shell selection '{raw}' was not found as a native \
                             pwsh.exe in the selected environment's PATH; refusing rather than \
                             substituting"
                        )
                    })?;
                    Ok(ResolvedShell {
                        dialect: ExecDialect::PowerShell7,
                        executable,
                    })
                }
                "sh" | "sh.exe" => Err(explicit_sh_refusal()),
                other if is_powershell_5_1_name(other) => Err(powershell_5_1_refusal()),
                other => Err(unsupported_explicit(other)),
            }
        }
        ShellSelection::Auto => {
            if let Some(executable) = find_git_bash(env) {
                return Ok(ResolvedShell {
                    dialect: ExecDialect::Bash,
                    executable,
                });
            }
            if let Some(executable) = find_pwsh(env) {
                return Ok(ResolvedShell {
                    dialect: ExecDialect::PowerShell7,
                    executable,
                });
            }
            Err(
                "no supported Windows shell found in the selected environment \
                 (verified native Git Bash preferred, PowerShell 7 fallback; WSL launchers \
                 excluded); refusing"
                    .to_string(),
            )
        }
    }
}

/// The complete child environment produced together with a resolved Windows
/// shell, used by the preparation layer above the executor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedShellEnv {
    pub shell: ResolvedShell,
    pub env: Vec<(OsString, OsString)>,
}

/// Build the J-1 child environment from the supplied host source and
/// resolve the Windows shell against that prepared environment's PATH.
pub fn prepare_shell_and_env(
    selection: ShellSelection<'_>,
    source_env: &[(OsString, OsString)],
    credential_vars: &[OsString],
    additions: &[(&str, &str)],
) -> Result<PreparedShellEnv, String> {
    let env = build_child_environment(source_env, credential_vars, additions);
    let shell = resolve_windows_shell(selection, &env)?;
    Ok(PreparedShellEnv { shell, env })
}

/// Validate a prepared environment for Windows: nonempty names without `=`
/// or NUL, values without NUL, well-formed representable UTF-16, and no
/// case-insensitive duplicate names. Errors are content-free, naming only
/// the entry index and defect class.
pub(crate) fn validate_prepared_env(env: &[(OsString, OsString)]) -> Result<(), String> {
    for (index, (name, value)) in env.iter().enumerate() {
        let name_units = wide(name);
        let value_units = wide(value);
        if name_units.is_empty() {
            return Err(format!(
                "prepared environment entry {index} has an empty name; refusing before acquisition"
            ));
        }
        if !is_well_formed_utf16(&name_units) || !is_well_formed_utf16(&value_units) {
            return Err(format!(
                "prepared environment entry {index} has unrepresentable UTF-16; refusing before acquisition"
            ));
        }
        if name_units.contains(&0) || name_units.contains(&(b'=' as u16)) {
            return Err(format!(
                "prepared environment entry {index} has an unrepresentable name; refusing before acquisition"
            ));
        }
        if value_units.contains(&0) {
            return Err(format!(
                "prepared environment entry {index} has an unrepresentable value; refusing before acquisition"
            ));
        }
        for (later_index, (other, _)) in env.iter().enumerate().skip(index + 1) {
            if env_names_equal(name, other) {
                return Err(format!(
                    "prepared environment entries {index} and {later_index} duplicate a name \
                     under the Windows comparison; refusing before acquisition"
                ));
            }
        }
    }
    Ok(())
}

/// Build the sorted, case-insensitive Windows Unicode environment block
/// (double-NUL terminated) from a validated prepared map. The block size is
/// validated against the transport ceiling before return.
pub(crate) fn build_windows_environment_block(
    env: &[(OsString, OsString)],
) -> Result<Vec<u16>, String> {
    validate_prepared_env(env)?;
    let mut entries: Vec<(String, String, &OsStr, &OsStr)> = env
        .iter()
        .map(|(name, value)| {
            let name_units = wide(name);
            let sort_key = String::from_utf16_lossy(&name_units).to_uppercase();
            let original = String::from_utf16_lossy(&name_units);
            (sort_key, original, name.as_os_str(), value.as_os_str())
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    if entries.is_empty() {
        return Ok(vec![0, 0]);
    }
    let mut block = Vec::new();
    for (_, _, name, value) in entries {
        block.extend(name.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    if block.len() > WINDOWS_ENV_BLOCK_MAX_UTF16 {
        return Err(format!(
            "Windows environment block representation is {} UTF-16 code units including \
             terminators, exceeding the {} UTF-16 code-unit limit; refusing before acquisition",
            block.len(),
            WINDOWS_ENV_BLOCK_MAX_UTF16
        ));
    }
    Ok(block)
}

fn sanitize_transport_env(
    env: &[(OsString, OsString)],
    injected_command: Option<&str>,
) -> Result<Vec<(OsString, OsString)>, String> {
    let mut sanitized: Vec<(OsString, OsString)> = env
        .iter()
        .filter(|(name, _)| !env_names_equal(name, OsStr::new(GIT_BASH_COMMAND_ENV)))
        .cloned()
        .collect();
    if let Some(command) = injected_command {
        sanitized.push((
            OsString::from(GIT_BASH_COMMAND_ENV),
            OsString::from(command),
        ));
    }
    validate_prepared_env(&sanitized)?;
    Ok(sanitized)
}

fn push_windows_quoted_arg(line: &mut Vec<u16>, arg: &OsStr) {
    let units = wide(arg);
    let needs_quotes = units.is_empty()
        || units
            .iter()
            .any(|&unit| unit == b' ' as u16 || unit == b'\t' as u16 || unit == b'"' as u16);
    if !needs_quotes {
        line.extend(units);
        return;
    }
    line.push(b'"' as u16);
    let mut backslashes = 0usize;
    for unit in units {
        if unit == b'\\' as u16 {
            backslashes += 1;
        } else if unit == b'"' as u16 {
            for _ in 0..=backslashes {
                line.push(b'\\' as u16);
            }
            line.push(b'"' as u16);
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                line.push(b'\\' as u16);
            }
            backslashes = 0;
            line.push(unit);
        }
    }
    // Backslashes immediately before the closing quote must be doubled so
    // the quote terminates the argument instead of being escaped.
    for _ in 0..backslashes * 2 {
        line.push(b'\\' as u16);
    }
    line.push(b'"' as u16);
}

fn build_windows_command_line(application: &Path, args: &[OsString]) -> Vec<u16> {
    let mut line = Vec::new();
    push_windows_quoted_arg(&mut line, application.as_os_str());
    for arg in args {
        line.push(b' ' as u16);
        push_windows_quoted_arg(&mut line, arg.as_os_str());
    }
    line.push(0);
    line
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        output.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        output.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            output.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
        if chunk.len() > 2 {
            output.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
    }
    output
}

fn powershell_encoded_command(command: &str) -> String {
    let mut bytes = Vec::with_capacity(command.len() * 2);
    for unit in command.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    base64_encode(&bytes)
}

fn git_bash_invocation_args() -> Vec<OsString> {
    vec![
        OsString::from("--noprofile"),
        OsString::from("--norc"),
        OsString::from("-c"),
        OsString::from(GIT_BASH_RUNNER),
    ]
}

fn powershell_invocation_args(command: &str) -> Vec<OsString> {
    vec![
        OsString::from("-NoLogo"),
        OsString::from("-NoProfile"),
        OsString::from("-NonInteractive"),
        OsString::from("-EncodedCommand"),
        OsString::from(powershell_encoded_command(command)),
    ]
}

fn validate_common(req: &PreparedExecRequest) -> Result<(), String> {
    if req.command.is_empty() {
        return Err("command is empty; refusing".to_string());
    }
    if req.command.contains('\0') {
        return Err("command contains NUL; refusing".to_string());
    }
    if req.timeout.is_zero() {
        return Err("prepared timeout is zero; outside the effective request domain".to_string());
    }
    if req.timeout.as_secs() > MAX_SHELL_TIMEOUT_S
        || (req.timeout.as_secs() == MAX_SHELL_TIMEOUT_S && req.timeout.subsec_nanos() > 0)
    {
        return Err(format!(
            "prepared timeout {:?} exceeds the {} s ceiling; preparation must clamp and report, \
             never pass an out-of-domain timeout to the executor",
            req.timeout, MAX_SHELL_TIMEOUT_S
        ));
    }
    if !req.cwd.is_absolute() {
        return Err(
            "pinned working directory is not absolute; refusing to fall back to an ancestor"
                .to_string(),
        );
    }
    if !req.cwd.is_dir() {
        return Err("pinned working directory does not exist or is not a directory".to_string());
    }
    if req.shell.executable.as_os_str().is_empty() || !req.shell.executable.is_absolute() {
        return Err(
            "pinned shell executable is not absolute; refusing to re-resolve it".to_string(),
        );
    }
    if wide(req.shell.executable.as_os_str()).contains(&0) || wide(req.cwd.as_os_str()).contains(&0)
    {
        return Err("pinned shell executable or working directory contains NUL".to_string());
    }
    Ok(())
}

fn recheck_pinned_executable(req: &PreparedExecRequest) -> Result<(), String> {
    match req.shell.dialect {
        ExecDialect::Bash => {
            if is_wsl_launcher_path(&req.shell.executable) {
                return Err(
                    "pinned shell executable is a WSL bash launcher, which is unsupported in \
                     V1; refusing rather than substituting"
                        .to_string(),
                );
            }
            if !verified_git_bash_launcher(&req.shell.executable) {
                return Err(
                    "pinned Git Bash executable is not a verified native Git Bash launcher; \
                     refusing to re-resolve or substitute"
                        .to_string(),
                );
            }
        }
        ExecDialect::PowerShell7 => {
            match file_name_lower(&req.shell.executable).as_deref() {
                Some("powershell") | Some("powershell.exe") => {
                    return Err(powershell_5_1_refusal());
                }
                Some("pwsh") | Some("pwsh.exe") => {}
                _ => {
                    return Err(
                        "pinned PowerShell 7 executable name is not pwsh.exe; refusing rather \
                         than substituting"
                            .to_string(),
                    );
                }
            }
            if !verified_pwsh(&req.shell.executable) {
                return Err(
                    "pinned executable lacks verified PowerShell 7 metadata; refusing"
                        .to_string(),
                );
            }
        }
        ExecDialect::Sh => {
            return Err(
                "sh transport is not supported on Windows in V1; refusing rather than \
                 substituting"
                    .to_string(),
            );
        }
    }
    Ok(())
}

/// Translate a prepared request into a fresh Windows supervisor spec.
/// Pinned ID, executable, cwd, timeout and clamp metadata are carried
/// unchanged; the environment is filtered for the reserved private variable
/// and then the exact transport representation is size-checked before any
/// custody reservation or native acquisition. Errors never echo command or
/// environment content.
pub(crate) fn spec_from_prepared(req: &PreparedExecRequest) -> Result<WindowsProcessSpec, String> {
    validate_common(req)?;
    validate_prepared_env(&req.env)?;
    recheck_pinned_executable(req)?;

    let (args, sanitized_env) = match req.shell.dialect {
        ExecDialect::Bash => (
            git_bash_invocation_args(),
            sanitize_transport_env(&req.env, Some(&req.command))?,
        ),
        ExecDialect::PowerShell7 => (
            powershell_invocation_args(&req.command),
            sanitize_transport_env(&req.env, None)?,
        ),
        ExecDialect::Sh => {
            return Err(
                "sh transport is not supported on Windows in V1; refusing rather than \
                 substituting"
                    .to_string(),
            );
        }
    };
    let environment_block = build_windows_environment_block(&sanitized_env)?;
    let command_line = build_windows_command_line(&req.shell.executable, &args);
    if command_line.len() > WINDOWS_COMMAND_LINE_MAX_UTF16 {
        return Err(format!(
            "Windows command line representation is {} UTF-16 code units including the \
             terminator, exceeding the {} UTF-16 code-unit limit; refusing before acquisition",
            command_line.len(),
            WINDOWS_COMMAND_LINE_MAX_UTF16
        ));
    }
    Ok(WindowsProcessSpec {
        execution_id: req.execution_id,
        application: req.shell.executable.clone(),
        command_line,
        cwd: req.cwd.clone(),
        environment_block,
        timeout: req.timeout,
        timeout_clamped: req.timeout_clamped,
        #[cfg(test)]
        stdio: None,
    })
}

/// Minimum interval between coalesced progress snapshots.
pub const SNAPSHOT_MIN_INTERVAL: Duration = Duration::from_millis(100);
/// Minimum new raw bytes before publishing a snapshot.
pub const SNAPSHOT_MIN_NEW_BYTES: usize = 4096;

type Mailboxes = Mutex<HashMap<DispatchId, Option<OutputSnapshot>>>;

struct ProgressMailbox<'a> {
    slots: &'a Mailboxes,
    dispatch: DispatchId,
    last_at: Option<Instant>,
    last_raw: usize,
}

impl<'a> ProgressMailbox<'a> {
    fn open(slots: &'a Mailboxes, dispatch: DispatchId) -> Result<Self, String> {
        let mut map = slots.lock().unwrap_or_else(|e| e.into_inner());
        // A malformed direct call cannot replace another worker's slot.
        let std::collections::hash_map::Entry::Vacant(entry) = map.entry(dispatch) else {
            return Err("dispatch already has an active progress mailbox".into());
        };
        entry.insert(None);
        Ok(Self {
            slots,
            dispatch,
            last_at: None,
            last_raw: 0,
        })
    }

    fn publish(&mut self, collector: &BoundedCollector) {
        let raw = collector.raw_bytes_observed();
        if raw.saturating_sub(self.last_raw) < SNAPSHOT_MIN_NEW_BYTES
            || self
                .last_at
                .is_some_and(|at| at.elapsed() < SNAPSHOT_MIN_INTERVAL)
        {
            return;
        }
        self.last_raw = raw;
        self.last_at = Some(Instant::now());
        let snapshot = collector.progress_snapshot();
        if let Ok(mut slots) = self.slots.try_lock() {
            if let Some(slot) = slots.get_mut(&self.dispatch) {
                *slot = Some(snapshot);
            }
        }
    }
}

impl Drop for ProgressMailbox<'_> {
    fn drop(&mut self) {
        self.slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.dispatch);
    }
}

/// Native Windows executor. Each instance uses the same process-wide
/// ownership registry. Shutdown permanently closes admission for all
/// instances. Session teardown must only cancel and transfer its worker.
///
/// Session polls single-slot mailboxes. No host progress sink runs on
/// the supervisor thread and no progress thread owns terminal delivery.
/// Host enablement still requires process-wide reverse-inheritance
/// protection and separate system resource limits.
pub struct WindowsShellExecutor {
    registry: WindowsOwnershipRegistry,
    mailboxes: Mailboxes,
}

impl WindowsShellExecutor {
    pub fn new() -> Self {
        Self {
            registry: WindowsOwnershipRegistry::new(),
            mailboxes: Mutex::default(),
        }
    }

    /// All ownership rows, including exceptional diagnostics sharing
    /// a dispatch and charged rows whose barrier report has expired.
    /// Keep a concrete facade for this view when attaching to Session.
    /// An empty outstanding-custody list alone cannot prove reclamation.
    pub fn resources(&self) -> Vec<ResourceStatus> {
        self.registry.resources()
    }
}

impl Default for WindowsShellExecutor {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellExecutor for WindowsShellExecutor {
    fn execute(
        &self,
        req: PreparedExecRequest,
        control: ExecControl,
        _sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        run_prepared(&self.registry, &self.mailboxes, &req, control)
    }

    fn custody_status(&self, id: CustodyId) -> Option<CustodyReport> {
        self.registry.status(id)
    }

    fn custody_status_for_dispatch(&self, dispatch: DispatchId) -> Option<CustodyReport> {
        self.registry.status_for_dispatch(dispatch)
    }

    fn outstanding_custody(&self) -> Vec<CustodyReport> {
        self.registry.outstanding()
    }

    fn shutdown(&self, deadline: Duration) -> ShutdownOutcome {
        self.registry.shutdown(deadline)
    }

    fn abandon_custody(&self, id: CustodyId) -> Option<CustodyReport> {
        self.registry.abandon(id)
    }

    fn acknowledge_custody(&self, id: CustodyId) {
        self.registry.acknowledge(id);
    }

    fn take_progress(&self, dispatch: DispatchId) -> Option<OutputSnapshot> {
        self.mailboxes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&dispatch)?
            .take()
    }
}

/// Execute one prepared request through the accepted Windows supervisor
/// using a fresh spec per attempt. Translation/recheck/capacity failures
/// return `SpawnFailed` before any reserve or acquisition; once the
/// supervisor creates a process its own outcome/cleanup taxonomy applies
/// unchanged. No retry or second shell is attempted.
fn run_prepared(
    registry: &WindowsOwnershipRegistry,
    mailboxes: &Mailboxes,
    req: &PreparedExecRequest,
    control: ExecControl,
) -> ExecResult {
    let started = Instant::now();
    let failed = |reason: String| ExecResult {
        execution_id: req.execution_id,
        outcome: ExecOutcome::SpawnFailed(reason),
        duration: started.elapsed(),
        timeout_clamped: req.timeout_clamped,
        output: OutputExcerpt::empty(),
        redactions: 0,
        cleanup: CleanupStatus::Complete,
        custody_id: None,
        stream: None,
    };
    if control.is_cancelled() {
        let mut result = failed(String::new());
        result.outcome = ExecOutcome::Cancelled;
        return result;
    }
    let mut spec = match spec_from_prepared(req) {
        Ok(spec) => spec,
        Err(reason) => return failed(reason),
    };
    let mut mailbox = match ProgressMailbox::open(mailboxes, req.dispatch_id) {
        Ok(mailbox) => mailbox,
        Err(reason) => return failed(reason),
    };
    execute_with_output(
        registry,
        req.dispatch_id,
        &mut spec,
        control,
        req.output_limits,
        req.redaction.secrets(),
        &mut |collector| mailbox.publish(collector),
    )
    .result
}

#[cfg(test)]
pub(crate) fn execute_prepared(
    registry: &WindowsOwnershipRegistry,
    dispatch_id: DispatchId,
    req: &PreparedExecRequest,
    control: ExecControl,
) -> ExecResult {
    let mut req = req.clone();
    req.dispatch_id = dispatch_id;
    run_prepared(registry, &Mutex::default(), &req, control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::ExecutionId;

    #[test]
    fn mailbox_enforces_both_thresholds_and_removes_slots_on_unwind() {
        use crate::exec::OutputLimits;
        let executor = WindowsShellExecutor::new();
        let dispatch = DispatchId::mint();
        let mut mailbox = ProgressMailbox::open(&executor.mailboxes, dispatch).unwrap();
        assert!(ProgressMailbox::open(&executor.mailboxes, dispatch).is_err());
        let mut c = BoundedCollector::with_redaction(OutputLimits::default(), &["TOPSECRET".into()]);
        c.push(&[b'a'; 4093]);
        mailbox.publish(&c);
        assert!(executor.take_progress(dispatch).is_none());
        c.push(b"TOP");
        mailbox.publish(&c);
        c.push(b"SECRET");
        c.push(&[b'b'; 4096]);
        mailbox.publish(&c);
        let first = executor.take_progress(dispatch).unwrap();
        assert_eq!(first.observed_bytes, 4096);
        assert!(!first.text.contains("TOP"));
        assert!(executor.take_progress(dispatch).is_none());
        // Advance past the interval without sleeping. Leave the second
        // snapshot unread and verify that the third replaces it.
        for byte in [b'c', b'd'] {
            mailbox.last_at = Some(Instant::now() - SNAPSHOT_MIN_INTERVAL);
            c.push(&[byte; 4096]);
            mailbox.publish(&c);
        }
        let last = executor.take_progress(dispatch).unwrap();
        assert!(last.text.contains("[redacted]") && last.text.contains('d'));
        assert!(last.boundary_safe_redaction && !last.text.contains("TOPSECRET"));
        assert!(executor.take_progress(dispatch).is_none());
        drop(mailbox);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut slot = ProgressMailbox::open(&executor.mailboxes, dispatch).unwrap();
            slot.publish(&c);
            panic!("unwind after publication");
        }));
        assert!(executor.mailboxes.lock().unwrap().is_empty());
    }

    fn spec_err(req: &PreparedExecRequest) -> String {
        match spec_from_prepared(req) {
            Ok(_) => panic!("request unexpectedly produced a spec"),
            Err(reason) => reason,
        }
    }

    #[test]
    fn base64_matches_padded_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn powershell_encoded_command_is_utf16le_base64() {
        assert_eq!(
            powershell_encoded_command("echo hi"),
            "ZQBjAGgAbwAgAGgAaQA="
        );
        // Non-ASCII uses UTF-16LE surrogate/code-unit bytes, not UTF-8.
        assert_eq!(powershell_encoded_command("\u{4e16}"), "Fk4=");
    }

    #[test]
    fn command_line_quoting_handles_spaces_quotes_and_trailing_backslashes() {
        let args = vec![
            OsString::from("plain"),
            OsString::from("a b"),
            OsString::from("quote\"inside"),
            OsString::from("trail\\"),
            OsString::from(""),
            OsString::from("trail space\\"),
            OsString::from("trail2 space\\\\"),
            OsString::from("a \"b\"\\"),
        ];
        let line =
            build_windows_command_line(Path::new(r"C:\Program Files\Git\bin\bash.exe"), &args);
        assert_eq!(line.last(), Some(&0));
        let text = String::from_utf16(&line[..line.len() - 1]).unwrap();
        assert_eq!(
            text,
            r#""C:\Program Files\Git\bin\bash.exe" plain "a b" "quote\"inside" trail\ "" "trail space\\" "trail2 space\\\\" "a \"b\"\\""#
        );
    }

    #[test]
    fn git_bash_runner_removes_private_variable_and_ends_with_eval() {
        assert!(GIT_BASH_RUNNER.contains("GEV_INTERNAL_SHELL_COMMAND"));
        assert!(
            GIT_BASH_RUNNER
                .find("unset GEV_INTERNAL_SHELL_COMMAND")
                .unwrap()
                < GIT_BASH_RUNNER.find("eval ").unwrap()
        );
        assert!(GIT_BASH_RUNNER.ends_with("eval -- \"$__gev_internal_command\""));
        assert!(!GIT_BASH_RUNNER.contains("__gev_internal_status"));
        assert!(!GIT_BASH_RUNNER.contains("exit"));
        let args = git_bash_invocation_args();
        assert_eq!(args.len(), 4);
        assert!(args.iter().all(|arg| !arg.to_string_lossy().contains('\n')));
    }

    #[test]
    fn prepared_env_validation_rejects_malformed_and_duplicates_content_free() {
        let cases: Vec<Vec<(OsString, OsString)>> = vec![
            vec![(OsString::from(""), OsString::from("x"))],
            vec![(OsString::from("A=B"), OsString::from("secret-value"))],
            vec![(OsString::from("A\0B"), OsString::from("secret-value"))],
            vec![(OsString::from("A"), OsString::from("secret\0value"))],
            vec![
                (OsString::from("Path"), OsString::from("one")),
                (OsString::from("PATH"), OsString::from("two")),
            ],
            vec![(
                OsString::from_wide(&[0xD800]),
                OsString::from("secret-value"),
            )],
            vec![(OsString::from("A"), OsString::from_wide(&[0xD800]))],
        ];
        for env in cases {
            let err = validate_prepared_env(&env).expect_err("malformed env must refuse");
            assert!(!err.contains("secret-value"), "{err}");
            assert!(!err.contains("PATH"), "{err}");
        }
    }

    #[test]
    fn environment_block_is_case_insensitively_sorted_and_double_nul_terminated() {
        let env = vec![
            (OsString::from("zeta"), OsString::from("3")),
            (OsString::from("Alpha"), OsString::from("1")),
            (OsString::from("beta"), OsString::from("2")),
        ];
        let block = build_windows_environment_block(&env).unwrap();
        assert_eq!(block.last(), Some(&0));
        assert_eq!(block[block.len() - 2], 0);
        let text: Vec<String> = block[..block.len() - 2]
            .split(|&unit| unit == 0)
            .map(|part| String::from_utf16(part).unwrap())
            .collect();
        assert_eq!(text, vec!["Alpha=1", "beta=2", "zeta=3"]);
    }

    #[test]
    fn environment_block_rejects_over_limit_without_leaking_content() {
        let secret = format!("SECRET_MARKER_{}", "x".repeat(40_000));
        let env = vec![(OsString::from("X"), OsString::from(secret))];
        let err = build_windows_environment_block(&env).expect_err("over env limit must refuse");
        assert!(err.contains("32767"), "{err}");
        assert!(err.contains("limit"), "{err}");
        assert!(!err.contains("SECRET_MARKER"), "{err}");
    }

    #[test]
    fn sanitize_transport_env_removes_reserved_name_case_insensitively() {
        let env = vec![
            (OsString::from("Keep"), OsString::from("yes")),
            (
                OsString::from("gev_internal_shell_command"),
                OsString::from("echo HIJACK"),
            ),
        ];
        let sanitized = sanitize_transport_env(&env, Some("echo real")).unwrap();
        assert_eq!(
            env_value(&sanitized, GIT_BASH_COMMAND_ENV),
            Some(OsStr::new("echo real"))
        );
        assert_eq!(sanitized.len(), 2);
        let pwsh = sanitize_transport_env(&env, None).unwrap();
        assert_eq!(env_value(&pwsh, GIT_BASH_COMMAND_ENV), None);
        assert_eq!(env_value(&pwsh, "Keep"), Some(OsStr::new("yes")));
    }

    #[test]
    fn prepared_request_validation_and_transport_shaping() {
        let root = crate::temp::TestDir::new("se2b2-unit-transport");
        let root_path = root.path();
        let git_root = root_path.join("Git");
        for dir in ["bin", "usr/bin", "cmd"] {
            std::fs::create_dir_all(git_root.join(dir)).unwrap();
        }
        for file in ["bin/bash.exe", "usr/bin/bash.exe", "cmd/git.exe"] {
            std::fs::write(git_root.join(file), b"MZfixture").unwrap();
        }
        let work = root_path.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let bash = git_root.join("bin").join("bash.exe");
        let make = |command: &str| PreparedExecRequest {
            execution_id: ExecutionId(7),
            dispatch_id: DispatchId(7),
            command: command.to_string(),
            shell: ResolvedShell {
                dialect: ExecDialect::Bash,
                executable: bash.clone(),
            },
            cwd: work.clone(),
            env: vec![(
                OsString::from("PATH"),
                OsString::from(r"C:\Windows\System32"),
            )],
            timeout: std::time::Duration::from_secs(30),
            timeout_clamped: false,
            output_limits: Default::default(),
            redaction: Default::default(),
        };
        let req = make("printf ok");
        let spec = spec_from_prepared(&req).unwrap();
        assert_eq!(spec.execution_id, ExecutionId(7));
        assert_eq!(spec.application, bash);
        assert_eq!(spec.cwd, work);
        assert_eq!(spec.timeout, req.timeout);
        assert!(!spec.timeout_clamped);
        assert_eq!(spec.command_line.last(), Some(&0));
        let line = String::from_utf16(&spec.command_line[..spec.command_line.len() - 1]).unwrap();
        assert!(line.contains("--noprofile --norc -c"));
        assert!(line.contains("GEV_INTERNAL_SHELL_COMMAND"));
        assert_eq!(
            git_bash_invocation_args()[3],
            OsString::from(GIT_BASH_RUNNER)
        );
        assert!(!line.contains("printf ok"), "command text must not be argv");
        let env_block = spec.environment_block;
        let env_entries: Vec<String> = env_block[..env_block.len() - 2]
            .split(|&unit| unit == 0)
            .map(|part| String::from_utf16(part).unwrap())
            .collect();
        assert!(env_entries
            .iter()
            .any(|entry| entry == "GEV_INTERNAL_SHELL_COMMAND=printf ok"));
        assert!(!env_entries
            .iter()
            .any(|entry| entry.contains("PATH=") && !entry.starts_with("PATH=")));

        // Rejections are pre-acquisition and content-free.
        let nul = make("printf secret\0value");
        let err = spec_err(&nul);
        assert!(err.contains("NUL") && !err.contains("secret"), "{err}");
        let empty = make("");
        assert!(spec_from_prepared(&empty).is_err());
        let zero = PreparedExecRequest {
            timeout: std::time::Duration::ZERO,
            ..make("true")
        };
        assert!(spec_from_prepared(&zero).is_err());
        let over_timeout = PreparedExecRequest {
            timeout: std::time::Duration::from_secs(MAX_SHELL_TIMEOUT_S + 1),
            ..make("true")
        };
        assert!(spec_from_prepared(&over_timeout).is_err());
        let ceiling = PreparedExecRequest {
            timeout: std::time::Duration::from_secs(MAX_SHELL_TIMEOUT_S),
            timeout_clamped: true,
            ..make("true")
        };
        assert!(spec_from_prepared(&ceiling).is_ok());
        let missing_cwd = PreparedExecRequest {
            cwd: root_path.join("absent"),
            ..make("true")
        };
        assert!(spec_from_prepared(&missing_cwd).is_err());
        let relative_cwd = PreparedExecRequest {
            cwd: PathBuf::from("relative"),
            ..make("true")
        };
        assert!(spec_from_prepared(&relative_cwd).is_err());
    }

    #[test]
    fn boundary_sizes_are_exact_and_names_the_limit() {
        let root = crate::temp::TestDir::new("se2b2-unit-boundary");
        let root_path = root.path();
        let git_root = root_path.join("Git");
        for dir in ["bin", "usr/bin", "cmd"] {
            std::fs::create_dir_all(git_root.join(dir)).unwrap();
        }
        for file in ["bin/bash.exe", "usr/bin/bash.exe", "cmd/git.exe"] {
            std::fs::write(git_root.join(file), b"MZfixture").unwrap();
        }
        let work = root_path.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let bash = git_root.join("bin").join("bash.exe");
        let env = vec![(
            OsString::from("PATH"),
            OsString::from(r"C:\Windows\System32"),
        )];

        let make = |command: String| PreparedExecRequest {
            execution_id: ExecutionId(1),
            dispatch_id: DispatchId(1),
            command,
            shell: ResolvedShell {
                dialect: ExecDialect::Bash,
                executable: bash.clone(),
            },
            cwd: work.clone(),
            env: env.clone(),
            timeout: std::time::Duration::from_secs(30),
            timeout_clamped: false,
            output_limits: Default::default(),
            redaction: Default::default(),
        };
        // Binary search the exact Git Bash command-length boundary in UTF-16 units.
        let mut lo = 1usize;
        let mut hi = WINDOWS_ENV_BLOCK_MAX_UTF16;
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            if spec_from_prepared(&make("x".repeat(mid))).is_ok() {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        assert!(spec_from_prepared(&make("x".repeat(lo))).is_ok());
        let err = spec_err(&make("x".repeat(lo + 1)));
        assert!(
            err.contains(&WINDOWS_ENV_BLOCK_MAX_UTF16.to_string()),
            "{err}"
        );
        assert!(err.contains("environment block"), "{err}");
        assert!(!err.contains("xxxxxxxx"), "{err}");

        // PowerShell 7 command-line boundary after Base64 expansion.
        let pwsh = find_pwsh(&std::env::vars_os().collect::<Vec<_>>()).unwrap();
        let make_pwsh = |command: String| PreparedExecRequest {
            shell: ResolvedShell {
                dialect: ExecDialect::PowerShell7,
                executable: pwsh.clone(),
            },
            ..make(command)
        };
        let mut lo = 1usize;
        let mut hi = WINDOWS_ENV_BLOCK_MAX_UTF16 * 2;
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            if spec_from_prepared(&make_pwsh("x".repeat(mid))).is_ok() {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        assert!(lo > 10_000 && lo < 14_000, "unexpected pwsh capacity {lo}");
        let spec = spec_from_prepared(&make_pwsh("x".repeat(lo))).unwrap();
        assert!(spec.command_line.len() <= WINDOWS_COMMAND_LINE_MAX_UTF16);
        assert!(
            spec.command_line.len() + 3 >= WINDOWS_COMMAND_LINE_MAX_UTF16,
            "boundary should be within one Base64 step of the limit: {}",
            spec.command_line.len()
        );
        let err = spec_err(&make_pwsh("x".repeat(lo + 1)));
        assert!(
            err.contains(&WINDOWS_COMMAND_LINE_MAX_UTF16.to_string()),
            "{err}"
        );
        assert!(err.contains("command line"), "{err}");
        assert!(!err.contains("xxxxxxxx"), "{err}");
    }
}

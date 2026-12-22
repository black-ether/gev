use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use super::super::super::{
    build_child_environment, env_names_equal, ExecDialect, PreparedExecRequest, ResolvedShell,
    MAX_SHELL_TIMEOUT_S,
};
use super::super::WindowsProcessSpec;
use super::resolution::{
    file_name_lower, is_wsl_launcher_path, powershell_5_1_refusal, resolve_windows_shell,
    verified_git_bash_launcher, verified_pwsh, ShellSelection,
};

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

pub(super) fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().collect()
}

fn is_well_formed_utf16(units: &[u16]) -> bool {
    char::decode_utf16(units.iter().copied()).all(|decoded| decoded.is_ok())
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

pub(super) fn sanitize_transport_env(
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
            for _ in 0..=backslashes * 2 {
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

pub(super) fn build_windows_command_line(application: &Path, args: &[OsString]) -> Vec<u16> {
    let mut line = Vec::new();
    push_windows_quoted_arg(&mut line, application.as_os_str());
    for arg in args {
        line.push(b' ' as u16);
        push_windows_quoted_arg(&mut line, arg.as_os_str());
    }
    line.push(0);
    line
}

pub(super) fn base64_encode(input: &[u8]) -> String {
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

pub(super) fn powershell_encoded_command(command: &str) -> String {
    let mut bytes = Vec::with_capacity(command.len() * 2);
    for unit in command.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    base64_encode(&bytes)
}

/// Prepended as its own statement before user source so `[Console]::Out` and
/// `[Console]::Error` use BOM-free UTF-8 regardless of the console code page
/// PowerShell inherited. `[Console]::InputEncoding` is not changed because
/// stdin is NUL and unrelated to captured output; `$OutputEncoding` is already
/// UTF-8 in PowerShell 7 and governs input to native commands, not console
/// writes.
pub(super) const POWERSHELL_UTF8_OUTPUT_PREAMBLE: &str =
    "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)";

pub(super) fn powershell_command_source(command: &str) -> String {
    let mut source =
        String::with_capacity(POWERSHELL_UTF8_OUTPUT_PREAMBLE.len() + 1 + command.len());
    source.push_str(POWERSHELL_UTF8_OUTPUT_PREAMBLE);
    source.push('\n');
    source.push_str(command);
    source
}

pub(super) fn git_bash_invocation_args() -> Vec<OsString> {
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
        OsString::from(powershell_encoded_command(&powershell_command_source(
            command,
        ))),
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

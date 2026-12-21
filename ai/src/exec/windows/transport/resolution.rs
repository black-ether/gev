use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use super::super::super::{env_names_equal, ExecDialect, ResolvedShell};
use super::encoding::wide;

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

pub(super) fn file_name_lower(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
}

fn path_component_eq(component: &OsStr, expected: &str) -> bool {
    component.to_string_lossy().eq_ignore_ascii_case(expected)
}

/// WSL launcher locations excluded from both automatic and explicit native
/// Git Bash selection (A6/blueprint §5).
pub(super) fn is_wsl_launcher_path(path: &Path) -> bool {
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
pub(super) fn verified_git_bash_launcher(path: &Path) -> bool {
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

pub(super) fn env_value<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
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
pub(super) fn verified_pwsh(path: &Path) -> bool {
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

pub(super) fn find_pwsh(env: &[(OsString, OsString)]) -> Option<PathBuf> {
    let path = env_value(env, "PATH");
    for directory in split_windows_path(path) {
        let candidate = directory.join("pwsh.exe");
        if verified_pwsh(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn powershell_5_1_refusal() -> String {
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

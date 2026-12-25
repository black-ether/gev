//! Pre-bind preparation for the ordinary embedded ask.
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use gev_ai::exec::{ExecScope, DETERMINISTIC_ENV_ADDITIONS};

use super::{fresh_dispatch_snapshot, FreshnessError, PreparedAsk, Selection};

pub(crate) enum ShellPreparation {
    Disabled,
    Enabled(Option<ExecScope>),
}

pub(crate) fn prepare(
    prepared: &PreparedAsk,
    ai_path: &Path,
    state_path: Option<&Path>,
    selection: &Selection,
) -> Result<ShellPreparation, FreshnessError> {
    if !prepared.config.capabilities.shell {
        return Ok(ShellPreparation::Disabled);
    }
    let names = match fresh_dispatch_snapshot(ai_path, state_path, &prepared.config, selection, true)? {
        Ok(names) => names,
        Err(reason) => {
            return Err(FreshnessError {
                detail: format!("{reason}; nothing was sent."),
                safe: "provider definitions could not be checked. Nothing was sent.",
            })
        }
    };
    let scope = std::env::current_dir().ok().and_then(|cwd| {
        let source = std::env::vars_os().collect();
        pin(cwd, source, names, &prepared.config.api_key_env).ok()
    });
    Ok(ShellPreparation::Enabled(scope))
}

// Windows hidden pseudo entries (`=C:`, Cygwin/MSYS `=::`, …) are not
// ordinary environment variables; drop the whole class before the prepared
// environment contract validates ordinary names.
#[cfg(windows)]
fn is_pseudo_name(name: &OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    name.encode_wide().next() == Some(b'=' as u16)
}

#[cfg(not(windows))]
fn is_pseudo_name(_: &OsStr) -> bool {
    false
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn pin(
    cwd: PathBuf,
    mut source: Vec<(OsString, OsString)>,
    names: Vec<OsString>,
    selected_name: &str,
) -> Result<ExecScope, &'static str> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    use gev_ai::exec::unix_shell::{prepare_shell_and_env, ShellSelection};
    #[cfg(windows)]
    use gev_ai::exec::windows_shell::{prepare_shell_and_env, validate_prepared_env, ShellSelection};

    if !cwd.is_absolute() || !cwd.is_dir() {
        return Err("the invocation directory is unavailable");
    }
    source.retain(|(name, _)| !is_pseudo_name(name));
    #[cfg(windows)]
    validate_prepared_env(&source).map_err(|_| "the inherited shell environment is invalid")?;

    let discovered = prepare_shell_and_env(ShellSelection::Auto, &source, &names, DETERMINISTIC_ENV_ADDITIONS)
        .map_err(|_| "no supported shell could be resolved")?;
    let mut scope = ExecScope::new(cwd, discovered.shell, source);
    scope.credential_vars = names;
    if scope.child_environment(Some(selected_name)) != discovered.env {
        return Err("discovery and execution would use different environments");
    }
    Ok(scope)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn pin(
    _: PathBuf,
    _: Vec<(OsString, OsString)>,
    _: Vec<OsString>,
    _: &str,
) -> Result<ExecScope, &'static str> {
    Err("this platform has no embedded shell executor")
}

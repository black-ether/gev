//! Pre-bind preparation for the ordinary embedded ask.
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use gev_ai::exec::{ExecScope, DETERMINISTIC_ENV_ADDITIONS};

use super::{fresh_dispatch_snapshot, FreshnessError, PreparedAsk, Selection};
use crate::prompt::SecretSetup;

pub(crate) enum ShellPreparation {
    Disabled,
    Ineligible(&'static str),
    Ready(ExecScope),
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
    let names = fresh_dispatch_snapshot(ai_path, state_path, &prepared.config, selection, true)?;
    if let Err(reason) = launch_eligibility(prepared.secret_setup, prepared.keyring_touched) {
        return Ok(ShellPreparation::Ineligible(reason));
    }
    let scope = names.and_then(|names| {
        let cwd = std::env::current_dir().map_err(|_| "the invocation directory is unavailable")?;
        let source = std::env::vars_os().collect();
        pin(cwd, source, names, &prepared.config.api_key_env)
    });
    Ok(match scope {
        Ok(scope) => ShellPreparation::Ready(scope),
        Err(reason) => ShellPreparation::Ineligible(reason),
    })
}

pub(crate) fn launch_eligibility(secret: SecretSetup, keyring_touched: bool) -> Result<(), &'static str> {
    if !cfg!(any(windows, target_os = "linux", target_os = "macos")) {
        return Err("this platform has no embedded shell executor");
    }
    match secret {
        SecretSetup::Unused => {}
        SecretSetup::ReaderRetained => return Err("the setup terminal reader could not be released"),
        SecretSetup::RestorationUncertain => return Err("setup terminal restoration could not be verified"),
    }
    if cfg!(target_os = "linux") && keyring_touched {
        return Err("the Linux Secret Service launch and descriptor path is not isolated");
    }
    Ok(())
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

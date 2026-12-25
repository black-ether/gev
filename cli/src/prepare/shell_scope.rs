//! Pre-bind preparation for the ordinary embedded ask.
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use gev_ai::client::{shell_credential_names, AiProviders};
use gev_ai::exec::{ExecScope, DETERMINISTIC_ENV_ADDITIONS};

use super::PreparedAsk;

pub(crate) enum ShellPreparation {
    Disabled,
    Enabled(Option<ExecScope>),
}

pub(crate) fn prepare(
    prepared: &PreparedAsk,
    ai_path: &Path,
    state_path: Option<&Path>,
) -> Result<ShellPreparation, String> {
    if !prepared.config.capabilities.shell {
        return Ok(ShellPreparation::Disabled);
    }
    let state = match state_path {
        Some(path) => gev_ai::aistate::read_document_checked(path).map_err(|reason| {
            format!(
                "the AI state file at {} could not be read reliably \
                 ({reason}); refusing to ask over stale security state. \
                 Fix or remove the file, or open gev-editor. Nothing \
                 was sent.",
                path.display()
            )
        })?,
        None => None,
    };
    let slice = state
        .as_ref()
        .map(gev_ai::aistate::parse_ai_value)
        .unwrap_or_default();
    let (_, file_names) = std::fs::read_to_string(ai_path)
        .ok()
        .and_then(|text| AiProviders::from_toml_str_with_credential_names(&text))
        .map_or_else(
            || (AiProviders::default(), None),
            |(providers, names)| (providers, Some(names)),
        );
    let names = file_names
        .and_then(|names| {
            shell_credential_names(&names, state.as_ref(), &slice, &prepared.config)
        })
        .ok_or_else(|| "provider definitions could not be checked. Nothing was sent.".to_string())?;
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

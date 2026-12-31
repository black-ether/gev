//! Pre-bind preparation for the ordinary embedded ask.
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use gev_ai::client::{shell_credential_names, AiConfig, AiProviders};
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
    let cwd = std::env::current_dir().ok();
    let source = std::env::vars_os().collect();
    prepare_from_source(prepared, ai_path, state_path, cwd, source)
}

/// Testable preparation core: apply the shared secret-name filter once to an
/// explicit source environment, then pin shell and scope from the result.
pub(crate) fn prepare_from_source(
    prepared: &PreparedAsk,
    ai_path: &Path,
    state_path: Option<&Path>,
    cwd: Option<PathBuf>,
    source: Vec<(OsString, OsString)>,
) -> Result<ShellPreparation, String> {
    if !prepared.config.capabilities.shell {
        return Ok(ShellPreparation::Disabled);
    }
    let names = credential_names(ai_path, state_path, &prepared.config)?;
    let scope = cwd.and_then(|cwd| {
        pin_with_allowlist(
            cwd,
            source,
            names,
            &prepared.config.api_key_env,
            &prepared.config.shell_env_allow,
        )
        .ok()
    });
    Ok(ShellPreparation::Enabled(scope))
}

/// Daemon-client filter policy: the user config allowlist and provider
/// credential names are read from the same config root the daemon uses.
/// Unreadable state/config is tolerated here (the daemon will refuse it);
/// falling back still strips suffix-shaped secrets.
pub(crate) fn daemon_client_filter_policy(
    ai_path: &Path,
    selection: &crate::prepare::Selection,
) -> (Vec<String>, Vec<OsString>) {
    let providers = AiProviders::load_from(ai_path);
    let state_path = ai_path.parent().map(|dir| dir.join("state.toml"));
    let slice = state_path
        .as_deref()
        .map(gev_ai::aistate::load_from_path)
        .unwrap_or_default();
    let profiles_dir = ai_path
        .parent()
        .map(|dir| dir.join("profiles"))
        .unwrap_or_default();
    let profile = gev_ai::profile::active_profile_name(
        &slice,
        gev_ai::profile::Frontend::Cli,
        selection.profile.as_deref(),
    )
    .ok()
    .and_then(|name| gev_ai::profile::load_profile_effective(&profiles_dir, &name).ok());
    let allowlist = profile
        .as_ref()
        .and_then(|profile| profile.shell_env_allow.clone())
        .unwrap_or_default();
    let config = profile
        .and_then(|profile| {
            gev_ai::profile::resolve_profile_config(&providers, &slice, &profile).ok()
        })
        .unwrap_or_default();
    let names = match credential_names(ai_path, state_path.as_deref(), &config) {
        Ok(names) => names,
        Err(_) => {
            let mut names = Vec::new();
            let mut add = |name: &str| {
                let name = name.trim();
                if !name.is_empty()
                    && !names
                        .iter()
                        .any(|n: &OsString| gev_ai::exec::env_names_equal(n, std::ffi::OsStr::new(name)))
                {
                    names.push(OsString::from(name));
                }
            };
            add(gev_ai::client::DEFAULT_KEY_ENV);
            add(&config.api_key_env);
            if let Some((_, file_names)) = std::fs::read_to_string(ai_path)
                .ok()
                .and_then(|text| AiProviders::from_toml_str_with_credential_names(&text))
            {
                for name in file_names {
                    add(&name);
                }
            }
            names
        }
    };
    (allowlist, names)
}

/// Enumerate the provider credential environment names excluded from
/// shell preparation. Embedded and daemon hosts share this check so
/// their pinned scopes use the same exclusions.
pub(crate) fn credential_names(
    ai_path: &Path,
    state_path: Option<&Path>,
    config: &AiConfig,
) -> Result<Vec<OsString>, String> {
    load_credential_names(ai_path, state_path, config, false)
}

pub(crate) fn job_credential_names(
    root: &Path,
    config: &AiConfig,
) -> Result<Vec<OsString>, String> {
    load_credential_names(&root.join("ai.toml"), Some(&root.join("state.toml")), config, true)
}

fn load_credential_names(
    ai_path: &Path,
    state_path: Option<&Path>,
    config: &AiConfig,
    allow_missing_config: bool,
) -> Result<Vec<OsString>, String> {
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
    let config_text = match std::fs::read_to_string(ai_path) {
        Ok(text) => Some(text),
        Err(error) if allow_missing_config && error.kind() == std::io::ErrorKind::NotFound => {
            Some(String::new())
        }
        Err(_) => None,
    };
    let (_, file_names) = config_text
        .and_then(|text| AiProviders::from_toml_str_with_credential_names(&text))
        .map_or_else(
            || (AiProviders::default(), None),
            |(providers, names)| (providers, Some(names)),
        );
    file_names
        .and_then(|names| shell_credential_names(&names, state.as_ref(), &slice, config))
        .ok_or_else(|| "provider definitions could not be checked. Nothing was sent.".to_string())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[allow(dead_code)]
pub(crate) fn pin(
    cwd: PathBuf,
    source: Vec<(OsString, OsString)>,
    names: Vec<OsString>,
    selected_name: &str,
) -> Result<ExecScope, &'static str> {
    pin_with_allowlist(cwd, source, names, selected_name, &[])
}

/// Prepare the pinned scope once, dropping secret-suffix names unless the
/// exact user allowlist restores them; provider credential names still win.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn pin_with_allowlist(
    cwd: PathBuf,
    source: Vec<(OsString, OsString)>,
    names: Vec<OsString>,
    selected_name: &str,
    allowlist: &[String],
) -> Result<ExecScope, &'static str> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    use gev_ai::exec::unix_shell::{prepare_shell_and_env, ShellSelection};
    #[cfg(windows)]
    use gev_ai::exec::windows_shell::{prepare_shell_and_env, ShellSelection};

    let source = gev_ai::exec::filter_secret_environment(&source, allowlist, &names);
    let source = gev_ai::exec::sanitize_environment(&source);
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
pub(crate) fn pin(
    _: PathBuf,
    _: Vec<(OsString, OsString)>,
    _: Vec<OsString>,
    _: &str,
) -> Result<ExecScope, &'static str> {
    Err("this platform has no embedded shell executor")
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(crate) fn pin_with_allowlist(
    _: PathBuf,
    _: Vec<(OsString, OsString)>,
    _: Vec<OsString>,
    _: &str,
    _: &[String],
) -> Result<ExecScope, &'static str> {
    Err("this platform has no embedded shell executor")
}

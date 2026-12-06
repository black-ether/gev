//! Shared configuration-path resolution
//! (A6c-3, D-A6c-3): the one home-directory
//! chain every gev configuration file resolves
//! through — `theme.toml`, `state.toml`,
//! `ai.toml`, and (A6e) `gevcard.toml`.
//!
//! The chain lived in the viewer's theme module
//! until this stage. It sits engine-side now
//! because every host — the editor today, the
//! future standalone interface next — must
//! resolve the same paths without depending on
//! the viewer; the theme module keeps its
//! public surface as delegating wrappers, so
//! every existing call site resolves unchanged.
//! No resolved path and no environment
//! precedence changed in the move: the A2
//! characterization pins (in the theme module's
//! tests, driving these functions through the
//! delegations) are the contract.
//!
//! The environment lookup is a parameter
//! throughout (the `*_with` shape), so the
//! whole chain is testable through fake
//! environments and no function here touches
//! the real environment on its own. This
//! module resolves paths and nothing else: the
//! persistence mechanism (`super::persist`)
//! takes the paths it is given, and the rrg
//! library's HOME-only `user_profile_dir` is a
//! separate, library-side matter this chain
//! deliberately does not derive from.

use std::ffi::OsString;
use std::path::PathBuf;

/// The user's home directory, resolved from an
/// environment lookup (a parameter, so the
/// tests can drive the whole chain without
/// touching the real environment). The first
/// variable that is set and non-empty wins:
/// `HOME`, then `USERPROFILE`, then `HOMEDRIVE`
/// + `HOMEPATH` combined. The fallbacks exist
/// for Windows, which does not define `HOME` as
/// an environment variable; on Unix the extra
/// variables are simply never set, so the chain
/// still ends at `HOME` there.
pub fn home_dir_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let var = |name: &str| get(name).filter(|v| !v.is_empty());
    if let Some(home) = var("HOME") {
        return Some(PathBuf::from(home));
    }
    if let Some(profile) = var("USERPROFILE") {
        return Some(PathBuf::from(profile));
    }
    if let (Some(drive), Some(path)) = (var("HOMEDRIVE"), var("HOMEPATH")) {
        let mut joined = drive;
        joined.push(&path);
        return Some(PathBuf::from(joined));
    }
    None
}

/// gev's configuration directory under a given
/// environment lookup: `<home>/.config/gev`, or
/// `None` when no home directory resolves (then
/// there is nowhere for any configuration file
/// to live, and every consumer degrades to its
/// no-config behavior).
pub fn config_dir_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    home_dir_with(get).map(|home| home.join(".config").join("gev"))
}

/// The path of a named file in gev's
/// configuration directory under a given
/// environment lookup — the shared resolution
/// every config file (`theme.toml`,
/// `state.toml`, `ai.toml`, later
/// `gevcard.toml`) goes through, so they all
/// follow the same home chain.
pub fn config_file_path_with(
    get: &dyn Fn(&str) -> Option<OsString>,
    name: &str,
) -> Option<PathBuf> {
    config_dir_with(get).map(|dir| dir.join(name))
}

/// The theme file's path under a given
/// environment lookup:
/// `<home>/.config/gev/theme.toml`.
pub fn theme_path_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    config_file_path_with(get, "theme.toml")
}

/// The persisted viewer-state file's path under
/// a given environment lookup:
/// `<home>/.config/gev/state.toml` — beside the
/// theme file, under the same home resolution.
pub fn state_path_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    config_file_path_with(get, "state.toml")
}

/// The gevcard credential store file's path
/// under a given environment lookup:
/// `<home>/.config/gev/gevcard.toml` — beside
/// the other configuration files, under the
/// same home resolution (A6e-E1).
pub fn gevcard_path_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    config_file_path_with(get, "gevcard.toml")
}

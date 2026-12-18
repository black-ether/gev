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

/// The environment variable that explicitly
/// selects gev's configuration root (A9.1a):
/// when set and non-empty, it IS the
/// configuration directory, ahead of the home
/// chain. Both hosts (the `gev` CLI and the
/// editor) resolve through this module, so one
/// variable moves the whole environment —
/// configuration, extension registry and the
/// file credential store — which is what makes
/// separated stable/development installations
/// possible. Native credential storage does NOT
/// follow the directory by itself; the keyring
/// backend namespaces its service by the
/// resolved configuration directory instead
/// (see `gevcard::keyring`), so the two never
/// disagree about which environment a credential
/// belongs to.
pub const CONFIG_DIR_ENV: &str = "GEV_CONFIG_DIR";

/// gev's configuration directory under a given
/// environment lookup: the explicit
/// [`CONFIG_DIR_ENV`] override when set and
/// non-empty, else `<home>/.config/gev`, or
/// `None` when neither resolves (then there is
/// nowhere for any configuration file to live,
/// and every consumer degrades to its no-config
/// behavior).
pub fn config_dir_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(dir) = get(CONFIG_DIR_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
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
/// The profiles directory under a given environment
/// lookup (C1): `<config root>/profiles` — one TOML
/// file per named profile.
pub fn profiles_dir_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    config_dir_with(get).map(|dir| dir.join("profiles"))
}

/// One profile file's path under a given environment
/// lookup. The name is NOT validated here — validation
/// and containment live in `crate::profile`, which
/// every caller loading a profile goes through.
pub fn profile_path_with(
    get: &dyn Fn(&str) -> Option<OsString>,
    name: &str,
) -> Option<PathBuf> {
    profiles_dir_with(get).map(|dir| dir.join(format!("{name}.toml")))
}

pub fn gevcard_path_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    config_file_path_with(get, "gevcard.toml")
}

/// The per-user persistent application-data directory for
/// gev: `<home>/.gev` under the same home chain every
/// configuration path uses. This is deliberately separate
/// from the configuration root (`~/.config/gev`, or
/// `GEV_CONFIG_DIR`) because it holds persistent
/// session recordings rather than configuration.
pub fn data_dir_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    home_dir_with(get).map(|home| home.join(".gev"))
}

/// The canonical default persistent recording root:
/// `<home>/.gev/sessions`. Only a requested recording
/// resolves/creates a session directory beneath it; path
/// resolution itself creates nothing.
pub fn sessions_dir_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    data_dir_with(get).map(|dir| dir.join("sessions"))
}

/// The environment variable that overrides the temporary
/// artifact root for CI or other isolated scratch runs.
/// When set and non-empty it takes the place of
/// `<home>/.gev/tmp`; the owner/purpose layout below is
/// still applied beneath it, so ownership boundaries never
/// change.
pub const TMP_DIR_ENV: &str = "GEV_TMP_DIR";

/// Temporary-artifact ownership convention:
/// `<tmp root>/<owner>/<purpose>/<artifact>`, where
/// `<tmp root>` is `GEV_TMP_DIR` when set and non-empty,
/// else `<home>/.gev/tmp`. gev owns only the `gev` subtree;
/// its two declared purposes are `tests` (test fixtures)
/// and `runtime` (short-lived runtime artifacts). A future
/// cleanup may remove only entries beneath a known owner and
/// purpose, never the shared tmp root, another owner's
/// subtree, or the persistent configuration/recording trees.
pub const TMP_OWNER: &str = "gev";
pub const TMP_TESTS: &str = "tests";
pub const TMP_RUNTIME: &str = "runtime";

/// The shared temporary-artifact root: `GEV_TMP_DIR` when
/// set and non-empty, else `<home>/.gev/tmp` under the same
/// home chain as every other gev path. Resolution creates
/// nothing.
pub fn tmp_root_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    // A whitespace-only override is treated as unset
    // (SE2 storage correction): it cannot name a usable
    // scratch root, and honouring it literally would
    // allocate beneath a directory named by spaces.
    if let Some(dir) = get(TMP_DIR_ENV)
        .filter(|v| !v.is_empty() && !v.to_string_lossy().trim().is_empty())
    {
        return Some(PathBuf::from(dir));
    }
    data_dir_with(get).map(|dir| dir.join("tmp"))
}

/// A purpose directory under the shared ownership layout:
/// `<tmp root>/<owner>/<purpose>`. The owner name is a
/// single path component and scopes future cleanup.
pub fn owned_tmp_dir_with(
    get: &dyn Fn(&str) -> Option<OsString>,
    owner: &str,
    purpose: &str,
) -> Option<PathBuf> {
    tmp_root_with(get).map(|root| root.join(owner).join(purpose))
}

/// The isolated test-fixture root: `<tmp root>/gev/tests`.
pub fn tests_tmp_dir_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    owned_tmp_dir_with(get, TMP_OWNER, TMP_TESTS)
}

/// The short-lived runtime-artifact root:
/// `<tmp root>/gev/runtime`.
pub fn runtime_tmp_dir_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    owned_tmp_dir_with(get, TMP_OWNER, TMP_RUNTIME)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn fake_env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn config_dir_defaults_to_home_chain() {
        let get = fake_env(&[("HOME", "/home/tester")]);
        assert_eq!(
            config_dir_with(&get),
            Some(PathBuf::from("/home/tester/.config/gev"))
        );
    }

    #[test]
    fn config_dir_env_override_wins_over_home() {
        let get = fake_env(&[
            ("HOME", "/home/tester"),
            ("GEV_CONFIG_DIR", "/srv/gev-dev/config"),
        ]);
        assert_eq!(
            config_dir_with(&get),
            Some(PathBuf::from("/srv/gev-dev/config"))
        );
        // Every config file follows the same root.
        assert_eq!(
            gevcard_path_with(&get),
            Some(PathBuf::from("/srv/gev-dev/config/gevcard.toml"))
        );
    }

    #[test]
    fn config_dir_empty_override_is_ignored() {
        let get = fake_env(&[("HOME", "/home/tester"), ("GEV_CONFIG_DIR", "")]);
        assert_eq!(
            config_dir_with(&get),
            Some(PathBuf::from("/home/tester/.config/gev"))
        );
    }

    #[test]
    fn sessions_dir_defaults_to_home_dot_gev_and_ignores_config_dir() {
        let get = fake_env(&[
            ("HOME", "/home/tester"),
            ("GEV_CONFIG_DIR", "/srv/gev-dev/config"),
        ]);
        assert_eq!(
            sessions_dir_with(&get),
            Some(PathBuf::from("/home/tester/.gev/sessions"))
        );
        // The home chain still supplies the fallback platforms.
        let windows = fake_env(&[("USERPROFILE", r"C:\Users\tester")]);
        assert_eq!(
            sessions_dir_with(&windows),
            Some(PathBuf::from(r"C:\Users\tester").join(".gev").join("sessions"))
        );
        assert_eq!(sessions_dir_with(&fake_env(&[])), None);
    }

    #[test]
    fn tmp_roots_follow_home_and_owner_purpose_layout() {
        let get = fake_env(&[
            ("HOME", "/home/tester"),
            ("GEV_CONFIG_DIR", "/srv/gev-dev/config"),
        ]);
        assert_eq!(
            tmp_root_with(&get),
            Some(PathBuf::from("/home/tester/.gev/tmp"))
        );
        assert_eq!(
            tests_tmp_dir_with(&get),
            Some(PathBuf::from("/home/tester/.gev/tmp/gev/tests"))
        );
        assert_eq!(
            runtime_tmp_dir_with(&get),
            Some(PathBuf::from("/home/tester/.gev/tmp/gev/runtime"))
        );
        assert_eq!(
            owned_tmp_dir_with(&get, "other", "work"),
            Some(PathBuf::from("/home/tester/.gev/tmp/other/work"))
        );
    }

    #[test]
    fn tmp_root_env_override_is_isolated_and_keeps_layout() {
        let get = fake_env(&[
            ("HOME", "/home/tester"),
            ("GEV_TMP_DIR", "/srv/gev-scratch"),
        ]);
        assert_eq!(tmp_root_with(&get), Some(PathBuf::from("/srv/gev-scratch")));
        assert_eq!(
            tests_tmp_dir_with(&get),
            Some(PathBuf::from("/srv/gev-scratch/gev/tests"))
        );
        assert_eq!(
            runtime_tmp_dir_with(&get),
            Some(PathBuf::from("/srv/gev-scratch/gev/runtime"))
        );
        // Empty override falls back to the home chain.
        let blank = fake_env(&[("HOME", "/home/tester"), ("GEV_TMP_DIR", "")]);
        assert_eq!(
            tests_tmp_dir_with(&blank),
            Some(PathBuf::from("/home/tester/.gev/tmp/gev/tests"))
        );
        // No home and no override resolves nothing.
        assert_eq!(tests_tmp_dir_with(&fake_env(&[])), None);
    }
}

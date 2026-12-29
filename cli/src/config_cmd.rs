//! `gev config` — the settings surface over `gev_ai::settings`. Bare
//! config on a terminal opens the interactive page (config_ui); otherwise
//! it prints usage, and list/set/unset work over the shared core.

use std::path::Path;

use gev_ai::aistate::AiSlice;
use gev_ai::profile::{self, Frontend, DEFAULT_PROFILE};
use gev_ai::settings::{self, Scope, SettingState, SettingsStore, Source};

use crate::{checked_slice, env_get, Prompt, TerminalPrompt};

const CONFIG_HELP: &str = "\
gev config — view and change settings

USAGE:
    gev config                    open the interactive settings page (TTY)
    gev config list [profile] [--json]
                                  list settings in groups
    gev config set [profile] <key> <value>
                                  validate and change one setting
    gev config unset [profile] <key>
                                  reset one setting to its default

A profile argument defaults to the currently assigned profile. Keys are
the settings registry's TOML keys, e.g. max_parallel_shell_calls,
capabilities.shell, sfx, segment_retention, shell_env_allow. Use `gev profile` for named
profiles and `gev model` for provider definitions.
";

/// Route entry: resolve configuration paths and run the verb.
pub fn config_command_route(args: &[String]) -> i32 {
    use std::io::IsTerminal as _;
    let mut prompt = TerminalPrompt::new();
    let paths = gev_ai::paths::config_file_path_with(&env_get, "ai.toml").map(|ai| {
        let state = gev_ai::paths::config_file_path_with(&env_get, "state.toml");
        let profiles = gev_ai::paths::profiles_dir_with(&env_get);
        (ai, state, profiles)
    });
    if args.is_empty()
        && std::io::stdout().is_terminal()
        && std::io::stdin().is_terminal()
    {
        if let Some((ai, state, profiles)) = paths.as_ref() {
            if let Some(profiles) = profiles.as_deref() {
                return crate::config_ui::run_config_page(ai.as_path(), state.as_deref(), profiles);
            }
        }
    }
    config_command(
        args,
        &mut prompt,
        paths.as_ref().map(|(ai, state, profiles)| {
            (ai.as_path(), state.as_deref(), profiles.as_deref())
        }),
    )
}

/// The testable command core, split from the route like `gev profile`.
pub fn config_command(
    args: &[String],
    prompt: &mut dyn Prompt,
    paths: Option<(&Path, Option<&Path>, Option<&Path>)>,
) -> i32 {
    let Some(first) = args.first().map(String::as_str) else {
        eprint!("{CONFIG_HELP}");
        return 2;
    };
    if args.len() == 1 && (first == "--help" || first == "-h") {
        print!("{CONFIG_HELP}");
        return 0;
    }
    let rest = &args[1..];
    match first {
        "list" => config_list(rest, prompt, paths),
        "set" => config_set(rest, prompt, paths),
        "unset" => config_unset(rest, prompt, paths),
        _ => {
            eprint!("{CONFIG_HELP}");
            2
        }
    }
}

fn usage(prompt: &mut dyn Prompt, message: &str) -> i32 {
    prompt.note(&format!("gev: {message}"));
    2
}

fn resolve_paths<'a>(
    prompt: &mut dyn Prompt,
    paths: Option<(&'a Path, Option<&'a Path>, Option<&'a Path>)>,
) -> Result<(&'a Path, Option<&'a Path>, &'a Path), i32> {
    let Some((ai_path, state_path, profiles_dir)) = paths else {
        prompt.note("gev: no configuration location could be resolved.");
        return Err(1);
    };
    let Some(profiles_dir) = profiles_dir else {
        prompt.note("gev: no configuration location could be resolved.");
        return Err(1);
    };
    Ok((ai_path, state_path, profiles_dir))
}

pub(crate) fn resolve_profile_argument(
    prompt: &mut dyn Prompt,
    state_path: Option<&Path>,
    explicit: Option<String>,
) -> Result<String, i32> {
    if let Some(name) = explicit {
        return Ok(name);
    }
    let slice = match state_path {
        Some(path) => checked_slice(prompt, Some(path))?,
        None => AiSlice::default(),
    };
    Ok(profile::assignment(&slice, Frontend::Cli)
        .unwrap_or(DEFAULT_PROFILE)
        .to_string())
}

fn config_list(
    args: &[String],
    prompt: &mut dyn Prompt,
    paths: Option<(&Path, Option<&Path>, Option<&Path>)>,
) -> i32 {
    let mut json = false;
    let mut profile_arg: Option<String> = None;
    for arg in args {
        if arg == "--json" {
            if json {
                return usage(prompt, "gev config list takes --json once.");
            }
            json = true;
        } else if arg.starts_with('-') {
            return usage(
                prompt,
                "usage: gev config list [profile] [--json] (see `gev config --help`)",
            );
        } else if profile_arg.is_none() {
            profile_arg = Some(arg.clone());
        } else {
            return usage(
                prompt,
                "usage: gev config list [profile] [--json] (see `gev config --help`)",
            );
        }
    }
    let (ai_path, state_path, profiles_dir) = match resolve_paths(prompt, paths) {
        Ok(paths) => paths,
        Err(code) => return code,
    };
    let profile = match resolve_profile_argument(prompt, state_path, profile_arg) {
        Ok(profile) => profile,
        Err(code) => return code,
    };
    let store = SettingsStore::new(profiles_dir, ai_path);
    let states = match store.state(&profile) {
        Ok(states) => states,
        Err(error) => {
            prompt.note(&format!("gev: {error}"));
            return 1;
        }
    };
    if json {
        let rows: Vec<serde_json::Value> = states
            .iter()
            .map(|state| {
                let mut row = serde_json::Map::new();
                row.insert("key".into(), serde_json::Value::String(state.def.key.to_string()));
                row.insert(
                    "label".into(),
                    serde_json::Value::String(state.def.label.to_string()),
                );
                row.insert(
                    "group".into(),
                    serde_json::Value::String(state.def.group.as_str().to_string()),
                );
                row.insert(
                    "value".into(),
                    serde_json::Value::String(state.display.clone()),
                );
                row.insert(
                    "source".into(),
                    serde_json::Value::String(state.source.as_str().to_string()),
                );
                row.insert(
                    "status".into(),
                    serde_json::Value::String(state.status.as_str().to_string()),
                );
                if let Some(reason) = state.status.reason() {
                    row.insert(
                        "reason".into(),
                        serde_json::Value::String(reason.to_string()),
                    );
                }
                serde_json::Value::Object(row)
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string(&rows).unwrap_or_else(|_| "[]".to_string())
        );
        return 0;
    }
    let mut group: Option<settings::Group> = None;
    for state in &states {
        let current = state.def.group;
        if group != Some(current) {
            println!("{}", current.as_str());
            if let Some(note) = settings::group_status_note(&states, current) {
                println!("  [{note}]");
            }
            group = Some(current);
        }
        if state.def.key == "context_window" && state.source == Source::NotDeclared {
            println!("  {}: (not declared)", state.def.label);
        } else {
            println!(
                "  {}: {} ({})",
                state.def.label,
                state.display,
                state.source.as_str()
            );
        }
    }
    0
}

fn config_set(
    args: &[String],
    prompt: &mut dyn Prompt,
    paths: Option<(&Path, Option<&Path>, Option<&Path>)>,
) -> i32 {
    let (profile_arg, key, raw_value) = match args {
        [key, value] => (None, key.as_str(), value.as_str()),
        [profile, key, value] => (Some(profile.clone()), key.as_str(), value.as_str()),
        _ => {
            return usage(
                prompt,
                "usage: gev config set [profile] <key> <value> (see `gev config --help`)",
            )
        }
    };
    let (ai_path, state_path, profiles_dir) = match resolve_paths(prompt, paths) {
        Ok(paths) => paths,
        Err(code) => return code,
    };
    let profile = match resolve_profile_argument(prompt, state_path, profile_arg) {
        Ok(profile) => profile,
        Err(code) => return code,
    };
    let Some(def) = settings::setting_def(key) else {
        prompt.note(&format!(
            "gev: unknown setting '{key}' — known settings: {}",
            settings::registry()
                .iter()
                .map(|def| def.key)
                .collect::<Vec<_>>()
                .join(", ")
        ));
        return 2;
    };
    let value = match def.parse_input(raw_value) {
        Ok(value) => value,
        Err(reason) => {
            prompt.note(&format!("gev: {reason}"));
            return 2;
        }
    };
    let store = SettingsStore::new(profiles_dir, ai_path);
    match store.set(&profile, key, value) {
        Ok(state) => {
            let marker = if def.scope == Scope::Global || state.source == Source::Global {
                "(global)".to_string()
            } else {
                format!("(profile {profile})")
            };
            println!("{} = {} {}", key, state.display, marker);
            0
        }
        Err(error) => {
            prompt.note(&format!("gev: {error}"));
            2
        }
    }
}

fn config_unset(
    args: &[String],
    prompt: &mut dyn Prompt,
    paths: Option<(&Path, Option<&Path>, Option<&Path>)>,
) -> i32 {
    let (profile_arg, key) = match args {
        [key] => (None, key.as_str()),
        [profile, key] => (Some(profile.clone()), key.as_str()),
        _ => {
            return usage(
                prompt,
                "usage: gev config unset [profile] <key> (see `gev config --help`)",
            )
        }
    };
    let (ai_path, state_path, profiles_dir) = match resolve_paths(prompt, paths) {
        Ok(paths) => paths,
        Err(code) => return code,
    };
    let profile = match resolve_profile_argument(prompt, state_path, profile_arg) {
        Ok(profile) => profile,
        Err(code) => return code,
    };
    if settings::setting_def(key).is_none() {
        prompt.note(&format!(
            "gev: unknown setting '{key}' — known settings: {}",
            settings::registry()
                .iter()
                .map(|def| def.key)
                .collect::<Vec<_>>()
                .join(", ")
        ));
        return 2;
    }
    let store = SettingsStore::new(profiles_dir, ai_path);
    match store.reset(&profile, key) {
        Ok(state) => {
            println!("{} = {} (default)", key, state.display);
            0
        }
        Err(error) => {
            prompt.note(&format!("gev: {error}"));
            2
        }
    }
}

/// Present one state's value with its profile-show default suffix, keeping
/// `gev profile show`'s wording while rendering from the shared state.
pub(crate) fn profile_show_value(state: &SettingState) -> String {
    match state.def.key {
        "provider" if state.source != Source::Profile => "(first defined provider)".to_string(),
        "model" if state.source != Source::Profile => {
            "(the provider's own default)".to_string()
        }
        "capabilities.shell" | "system_prompt_extra" => state.display.clone(),
        _ if state.source == Source::Default => {
            if matches!(state.def.kind, settings::Kind::List)
                && matches!(&state.value, settings::SettingValue::List(entries) if entries.is_empty())
            {
                "(profile default: empty)".to_string()
            } else {
                format!("{} (profile default)", state.display)
            }
        }
        _ => state.display.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct NotePrompt {
        notes: Vec<String>,
    }

    impl Prompt for NotePrompt {
        fn interactive(&self) -> bool {
            false
        }
        fn note(&mut self, text: &str) {
            self.notes.push(text.to_string());
        }
        fn line(&mut self, _label: &str) -> Option<String> {
            None
        }
        fn secret(&mut self, _label: &str) -> Option<String> {
            None
        }
        fn confirm(&mut self, _label: &str) -> bool {
            false
        }
    }

    struct Home {
        root: gev_ai::temp::TestDir,
    }

    impl Home {
        fn new(tag: &str) -> Home {
            let root = gev_ai::temp::TestDir::new(&format!("gev-config-cli-{tag}"));
            std::fs::create_dir_all(root.join("profiles")).unwrap();
            std::fs::write(
                root.join("ai.toml"),
                "# settings comment\nprovider = \"Alpha\"\n\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n[[models]]\nprovider = \"Alpha\"\nmodel = \"a-1\"\ncontext_window = 128000\n",
            )
            .unwrap();
            std::fs::write(
                root.join("profiles").join("work.toml"),
                "provider = \"Alpha\"\nmax_parallel_shell_calls = 4\n",
            )
            .unwrap();
            Home { root }
        }
        fn paths(&self) -> (PathBuf, PathBuf, PathBuf) {
            (
                self.root.join("ai.toml"),
                self.root.join("state.toml"),
                self.root.join("profiles"),
            )
        }
        fn run(&self, args: &[&str]) -> (i32, NotePrompt) {
            let (ai, state, profiles) = self.paths();
            let mut prompt = NotePrompt { notes: Vec::new() };
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            let code = config_command(
                &args,
                &mut prompt,
                Some((&ai, Some(&state), Some(&profiles))),
            );
            (code, prompt)
        }
    }

    #[test]
    fn bare_config_prints_usage_and_help_lists_verbs() {
        let home = Home::new("usage");
        let (code, _) = home.run(&[]);
        assert_eq!(code, 2);
        let (code, _) = home.run(&["--help"]);
        assert_eq!(code, 0);
        assert!(CONFIG_HELP.contains("gev config list"));
        assert!(CONFIG_HELP.contains("gev config set"));
        assert!(CONFIG_HELP.contains("gev config unset"));
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn list_set_unset_happy_named_profile_and_json_shape() {
        let home = Home::new("happy");
        let (_, state_path, profile) = home.paths();
        std::fs::write(
            &state_path,
            "profile_cli = \"work\"\n",
        )
        .unwrap();

        // Default profile argument follows the CLI assignment.
        let (code, _) = home.run(&["list"]);
        assert_eq!(code, 0);

        // Named profile list and set.
        let (code, _) = home.run(&["list", "work"]);
        assert_eq!(code, 0);
        let (code, prompt) = home.run(&["set", "work", "max_parallel_shell_calls", "7"]);
        assert_eq!(code, 0, "{:?}", prompt.notes);
        let text = std::fs::read_to_string(profile.join("work.toml")).unwrap();
        assert!(text.contains("max_parallel_shell_calls = 7"), "{text}");
        let (code, prompt) = home.run(&["unset", "work", "max_parallel_shell_calls"]);
        assert_eq!(code, 0, "{:?}", prompt.notes);
        let text = std::fs::read_to_string(profile.join("work.toml")).unwrap();
        assert!(!text.contains("max_parallel_shell_calls ="), "{text}");

        let (code, prompt) = home.run(&["set", "work", "shell_env_allow", "GITHUB_TOKEN,NPM_TOKEN"]);
        assert_eq!(code, 0, "{:?}", prompt.notes);
        let text = std::fs::read_to_string(profile.join("work.toml")).unwrap();
        assert!(
            text.contains("shell_env_allow = \"GITHUB_TOKEN,NPM_TOKEN\""),
            "{text}"
        );
        assert_eq!(
            gev_ai::profile::load_profile(&profile, "work")
                .unwrap()
                .shell_env_allow,
            Some(vec!["GITHUB_TOKEN".to_string(), "NPM_TOKEN".to_string()])
        );
        let (code, prompt) = home.run(&["unset", "work", "shell_env_allow"]);
        assert_eq!(code, 0, "{:?}", prompt.notes);
        let text = std::fs::read_to_string(profile.join("work.toml")).unwrap();
        assert!(!text.contains("shell_env_allow ="), "{text}");

        // The built-in default materialises default.toml on first write.
        let (code, prompt) = home.run(&["set", "default", "reasoning_lines", "5"]);
        assert_eq!(code, 0, "{:?}", prompt.notes);
        assert!(profile.join("default.toml").exists());

        // JSON shape.
        let (code, _) = home.run(&["list", "work", "--json"]);
        assert_eq!(code, 0);
        // The command prints through stdout in production; parse the same
        // shape through the core here to avoid capturing process stdout.
        let store = SettingsStore::new(&profile, home.root.join("ai.toml"));
        let states = store.state("work").unwrap();
        let row = &states[0];
        assert_eq!(row.def.key, "provider");
        assert_eq!(row.source, Source::Profile);
        assert!(!states.iter().any(|state| state.def.scope == Scope::Global && state.source != Source::Default));
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn invalid_set_refuses_exit_2_and_writes_nothing() {
        let home = Home::new("invalid");
        let (_, _, profile) = home.paths();
        let path = profile.join("work.toml");
        let before = std::fs::read_to_string(&path).unwrap();
        for args in [
            &["set", "work", "max_parallel_shell_calls", "99"][..],
            &["set", "work", "reasoning_lines", "nope"][..],
            &["set", "work", "segment_retention", "days:N"][..],
            &["set", "work", "intelligent_tool_result_trim_bypass_extensions", "md"][..],
            &["set", "work", "collapse_target_percent", "70"][..],
            &["set", "work", "bogus", "1"][..],
        ] {
            let (code, prompt) = home.run(args);
            assert_eq!(code, 2, "args {args:?}");
            assert!(!prompt.notes.is_empty(), "named error for {args:?}");
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                before,
                "refusal wrote nothing for {args:?}"
            );
        }
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn default_legacy_fields_route_to_ai_root_and_named_profiles_stay_local() {
        let home = Home::new("default-routing");
        let ai_path = home.root.join("ai.toml");
        let default_file = home.paths().2.join("default.toml");
        let ai_before = std::fs::read_to_string(&ai_path).unwrap();
        assert!(ai_before.contains("provider = \"Alpha\""));
        // Remove the root provider so the set below is observable.
        let ai_without_provider = ai_before.replace("provider = \"Alpha\"\n\n", "");
        std::fs::write(&ai_path, &ai_without_provider).unwrap();

        for (key, value, expected) in [
            ("provider", "Beta", "provider = \"Beta\""),
            ("model", "b-1", "model = \"b-1\""),
            ("system_prompt_extra", "be terse", "system_prompt_extra = \"be terse\""),
        ] {
            let (code, prompt) = home.run(&["set", "default", key, value]);
            assert_eq!(code, 0, "{key}: {:?}", prompt.notes);
            assert!(prompt.notes.is_empty(), "{key} warns: {:?}", prompt.notes);
            let text = std::fs::read_to_string(&ai_path).unwrap();
            let table: toml::Value = toml::from_str(&text).unwrap();
            let table = table.as_table().unwrap();
            assert_eq!(
                table.get(key).and_then(|value| value.as_str()),
                Some(value),
                "{key}: {text}"
            );
            assert!(text.contains(expected), "{key}: {text}");
            assert!(!default_file.exists(), "{key} created default.toml");
        }
        let text = std::fs::read_to_string(&ai_path).unwrap();
        assert!(text.contains("# settings comment"), "{text}");

        let (code, prompt) = home.run(&["list", "default", "--json"]);
        assert_eq!(code, 0, "{:?}", prompt.notes);
        assert!(prompt.notes.is_empty(), "{:?}", prompt.notes);
        // JSON goes to stdout in production; verify the same routing through
        // the shared store's source tags.
        let store = SettingsStore::new(home.paths().2, ai_path.clone());
        for key in ["provider", "model", "system_prompt_extra"] {
            let state = store
                .state("default")
                .unwrap()
                .into_iter()
                .find(|state| state.def.key == key)
                .unwrap();
            assert_eq!(state.source, Source::Global, "{key}");
        }

        for key in ["provider", "model", "system_prompt_extra"] {
            let (code, prompt) = home.run(&["unset", "default", key]);
            assert_eq!(code, 0, "{key}: {:?}", prompt.notes);
        }
        let text = std::fs::read_to_string(&ai_path).unwrap();
        let table: toml::Value = toml::from_str(&text).unwrap();
        let table = table.as_table().unwrap();
        for key in ["provider", "model", "system_prompt_extra"] {
            assert!(!table.contains_key(key), "{key} remained: {text}");
        }
        assert!(!default_file.exists());

        // Named profile still writes profiles/<name>.toml.
        let (code, prompt) = home.run(&["set", "work", "system_prompt_extra", "named"]);
        assert_eq!(code, 0, "{:?}", prompt.notes);
        let work = std::fs::read_to_string(home.paths().2.join("work.toml")).unwrap();
        assert!(work.contains("system_prompt_extra = \"named\""), "{work}");
        let text = std::fs::read_to_string(&ai_path).unwrap();
        assert!(!text.contains("system_prompt_extra ="), "{text}");
    }

    #[test]
    fn new_display_settings_are_wired_through_list_and_set() {
        let home = Home::new("new-display");
        for (key, value) in [("reasoning_keep", "on"), ("turn_summary", "off")] {
            let (code, prompt) = home.run(&["set", "work", key, value]);
            assert_eq!(code, 0, "{key}: {:?}", prompt.notes);
            assert!(prompt.notes.is_empty(), "{key}: {:?}", prompt.notes);
            let text = std::fs::read_to_string(home.paths().2.join("work.toml")).unwrap();
            assert!(
                text.contains(&format!("{key} = \"{value}\"")),
                "{key}: {text}"
            );
        }
        let store = SettingsStore::new(home.paths().2, home.paths().0);
        let states = store.state("work").unwrap();
        assert!(
            !states.iter().any(|state| state.def.key == "context_policy"),
            "removed Editor context row is not listed"
        );
        for (key, value) in [("reasoning_keep", "on"), ("turn_summary", "off")] {
            let state = states
                .iter()
                .find(|state| state.def.key == key)
                .unwrap_or_else(|| panic!("missing listed setting {key}"));
            assert_eq!(state.source, Source::Profile, "{key}");
            assert_eq!(state.value, settings::SettingValue::Pick(value.to_string()), "{key}");
            assert_eq!(state.display, value, "{key}");
        }
        let (code, prompt) = home.run(&["set", "work", "context_policy", "folded"]);
        assert_eq!(code, 2, "removed registry key is not settable");
        assert!(prompt.notes.iter().any(|note| note.contains("unknown setting 'context_policy'")));
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn global_set_reset_through_cli_preserves_ai_comments() {
        let home = Home::new("global");
        let (code, prompt) = home.run(&["set", "work", "sfx", "on"]);
        assert_eq!(code, 0, "{:?}", prompt.notes);
        let text = std::fs::read_to_string(home.root.join("ai.toml")).unwrap();
        assert!(text.contains("# settings comment"), "{text}");
        assert!(text.contains("sfx = \"on\""), "{text}");
        let (code, prompt) = home.run(&["unset", "work", "segment_retention"]);
        assert_eq!(code, 0, "{:?}", prompt.notes);
        let text = std::fs::read_to_string(home.root.join("ai.toml")).unwrap();
        assert!(text.contains("# settings comment"), "{text}");
        assert!(!text.contains("segment_retention ="), "{text}");
        std::fs::remove_dir_all(&home.root).ok();
    }
}

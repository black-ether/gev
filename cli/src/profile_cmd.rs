//! `gev profile` — the minimum CLI surface for named
//! configuration profiles (C1): list, show, create
//! (with effective capture), copy, remove, and
//! per-frontend assignment (`use`). All profile logic
//! lives in `gev_ai::profile`; this module is argument
//! handling and plain-language output only.

use std::path::{Path, PathBuf};

use gev_ai::aistate::AiSlice;
use gev_ai::client::AiProviders;
use gev_ai::profile::{
    self, Frontend, Profile, ProfileEntry, DEFAULT_PROFILE,
};
use gev_ai::settings::{Scope, SettingsStore};

use crate::{checked_slice, env_get, Prompt, TerminalPrompt};

const PROFILE_HELP: &str = "\
gev profile — named configuration profiles

USAGE:
    gev profile                   list profiles and assignments
    gev profile list              same as above
    gev profile show <name>       show a profile and its effective resolution
    gev profile create <name>     create a profile from a commented template
    gev profile create <name> --from-effective
                                  create it as a frozen capture of the
                                  configuration gev currently resolves
    gev profile create <name> --from <other>
                                  create it as a snapshot of another profile
    gev profile copy <from> <to>  duplicate a profile file
    gev profile rm <name>         remove a profile (assignments naming it
                                  refuse until reassigned — nothing is
                                  silently retargeted)
    gev profile use <name>        gev asks under this profile from now on
    gev profile use <name> editor gev-editor opens under this profile

A profile sets provider/model selection, the user system prompt, the
context policy and the [capabilities] section for the frontends
assigned to it. Shell execution is on by default: an omitted
capabilities.shell means enabled, shell = false is a standing
opt-out, and shell = true states the default explicitly. For a
one-invocation opt-out without editing a profile, use
`gev --no-shell \"task\"`; -a/--agent is accepted and does nothing.
Provider definitions and credentials
are shared and stay under `gev model`. The 'default' profile is an
ordinary profile, selected automatically when no other profile is chosen.
";

/// The route entry: resolve the configuration paths,
/// then run the verb.
pub fn profile_command_route(args: &[String]) -> i32 {
    let mut prompt = TerminalPrompt::new();
    let paths = gev_ai::paths::config_file_path_with(&env_get, "ai.toml").map(|ai| {
        let state = gev_ai::paths::config_file_path_with(&env_get, "state.toml");
        let profiles = gev_ai::paths::profiles_dir_with(&env_get);
        (ai, state, profiles)
    });
    profile_command(
        args,
        &mut prompt,
        paths.as_ref().map(|(ai, state, profiles)| {
            (ai.as_path(), state.as_deref(), profiles.as_deref())
        }),
    )
}

/// The testable core, split from the route like the
/// `gev model` verbs: `paths` is (ai.toml, state.toml,
/// profiles dir).
pub fn profile_command(
    args: &[String],
    prompt: &mut dyn Prompt,
    paths: Option<(&Path, Option<&Path>, Option<&Path>)>,
) -> i32 {
    if args.is_empty() || args[0] == "list" {
        if args.len() > 1 {
            return usage(prompt, "gev profile list takes no arguments.");
        }
        return list_profiles(prompt, paths);
    }
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        print!("{PROFILE_HELP}");
        return 0;
    }
    let Some((ai_path, state_path, profiles_dir)) = paths else {
        prompt.note("gev: no configuration location could be resolved.");
        return 1;
    };
    let Some(profiles_dir) = profiles_dir else {
        prompt.note("gev: no configuration location could be resolved.");
        return 1;
    };
    match args[0].as_str() {
        "show" if args.len() == 2 => show_profile(prompt, ai_path, state_path, profiles_dir, &args[1]),
        "create" if args.len() >= 2 => create_profile_cmd(
            prompt,
            ai_path,
            state_path,
            profiles_dir,
            &args[1],
            &args[2..],
        ),
        "copy" if args.len() == 3 => {
            copy_profile_cmd(prompt, profiles_dir, &args[1], &args[2])
        }
        "rm" if args.len() == 2 => remove_profile_cmd(prompt, state_path, profiles_dir, &args[1]),
        "use" if args.len() == 2 || args.len() == 3 => assign_profile_cmd(
            prompt,
            state_path,
            profiles_dir,
            &args[1],
            args.get(2).map(String::as_str),
        ),
        _ => usage(
            prompt,
            "usage: gev profile [list | show <name> | create <name> [--from-effective | --from <name>] | copy <from> <to> | rm <name> | use <name> [editor]] (see `gev profile --help`)",
        ),
    }
}

fn usage(prompt: &mut dyn Prompt, message: &str) -> i32 {
    prompt.note(&format!("gev: {message}"));
    2
}

fn load_slice(prompt: &mut dyn Prompt, state_path: Option<&Path>) -> Result<AiSlice, i32> {
    match state_path {
        Some(path) => checked_slice(prompt, Some(path)),
        None => Ok(AiSlice::default()),
    }
}

fn list_profiles(prompt: &mut dyn Prompt, paths: Option<(&Path, Option<&Path>, Option<&Path>)>) -> i32 {
    let Some((_, state_path, profiles_dir)) = paths else {
        // No resolvable config root: only the virtual default exists.
        println!("  default (no file yet)");
        return 0;
    };
    let slice = match load_slice(prompt, state_path) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    let dir = profiles_dir.map(PathBuf::from).unwrap_or_default();
    let cli_assignment = profile::assignment(&slice, Frontend::Cli);
    let editor_assignment = profile::assignment(&slice, Frontend::Editor);
    println!(
        "assignments: gev → {}, gev-editor → {}",
        cli_assignment.unwrap_or(DEFAULT_PROFILE),
        editor_assignment.unwrap_or(DEFAULT_PROFILE)
    );
    if let Some(problem) = profile::profiles_dir_problem(&dir) {
        println!("  ! {problem}");
    }
    for entry in profile::list_profiles(&dir) {
        match &entry {
            ProfileEntry::Builtin => println!("  default (no file yet)"),
            ProfileEntry::Valid(p) => {
                let provider = p.provider.as_deref().unwrap_or("(first defined)");
                println!("  {} — provider {provider}", p.name);
            }
            ProfileEntry::Malformed { name, reason } => {
                println!("  {name} — MALFORMED: {reason}");
            }
        }
    }
    0
}

fn show_profile(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
    profiles_dir: &Path,
    name: &str,
) -> i32 {
    let store = SettingsStore::new(profiles_dir, ai_path);
    let loaded = match store.load_profile(name) {
        Ok(p) => p,
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            return 1;
        }
    };
    let states = match store.state(name) {
        Ok(states) => states,
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            return 1;
        }
    };
    println!(
        "profile '{}' ({})",
        loaded.name,
        profile::profile_path(profiles_dir, name).display()
    );
    let mut group: Option<gev_ai::settings::Group> = None;
    for state in states
        .iter()
        .filter(|state| state.def.scope == Scope::Profile)
    {
        if group != Some(state.def.group) {
            group = Some(state.def.group);
            if let Some(note) =
                gev_ai::settings::group_status_note(&states, state.def.group)
            {
                println!("  [{note}]");
            }
        }
        println!(
            "  {}: {}",
            state.def.key,
            crate::config_cmd::profile_show_value(state)
        );
    }
    // The effective resolution, when a configuration
    // exists to resolve against.
    if ai_path.exists() {
        let slice = match load_slice(prompt, state_path) {
            Ok(slice) => slice,
            Err(code) => return code,
        };
        let providers = AiProviders::load_from(ai_path);
        match profile::resolve_profile_config(&providers, &slice, &loaded) {
            Ok(cfg) => {
                println!(
                    "  effective: {} / {} (context policy {}, SHELL {})",
                    cfg.provider_name,
                    if cfg.model.is_empty() { "(no model)" } else { &cfg.model },
                    cfg.context_policy.as_str(),
                    if cfg.capabilities.shell {
                        "enabled"
                    } else {
                        "disabled"
                    }
                );
            }
            Err(e) => println!("  effective: {e}"),
        }
    }
    0
}

fn create_profile_cmd(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
    profiles_dir: &Path,
    name: &str,
    rest: &[String],
) -> i32 {
    if let Err(e) = profile::validate_profile_name(name) {
        prompt.note(&format!("gev: {e}"));
        return 1;
    }
    enum Source {
        Template,
        Effective,
        From(String),
    }
    let source = match rest {
        [] => Source::Template,
        [flag] if flag == "--from-effective" => Source::Effective,
        [flag, other] if flag == "--from" => Source::From(other.clone()),
        _ => {
            return usage(
                prompt,
                "gev profile create takes [--from-effective | --from <name>] and nothing else.",
            )
        }
    };
    let contents = match source {
        Source::Template => profile::profile_template(name),
        Source::From(other) => {
            // A capture writes the source's EFFECTIVE values, frozen —
            // never its raw omissions, for default and named profiles alike.
            return capture_from_profile(
                prompt, ai_path, state_path, profiles_dir, name, &other,
            );
        }
        Source::Effective => {
            return capture_effective(prompt, ai_path, state_path, profiles_dir, name)
        }
    };
    match profile::create_profile_file(profiles_dir, name, &contents) {
        Ok(path) => {
            println!("gev: created profile '{name}' at {}", path.display());
            0
        }
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            1
        }
    }
}

/// Capture the currently effective configuration as a
/// frozen profile (C1.2): the values written are the
/// RESOLVED configuration values. Where resolved
/// values and wire behavior differ — the default
/// profile's CLI prompt pin — the difference is
/// disclosed, in the output and in the file, never
/// smoothed over.
fn capture_effective(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
    profiles_dir: &Path,
    name: &str,
) -> i32 {
    if !ai_path.exists() {
        prompt.note(&format!(
            "gev: no configuration exists yet (no ai.toml at {}), so there is no effective configuration to capture.",
            ai_path.display()
        ));
        return 1;
    }
    let slice = match load_slice(prompt, state_path) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    let providers = AiProviders::load_from(ai_path);
    let cfg = match crate::resolve_selection(
        &providers,
        &slice,
        &crate::Selection::default(),
        profiles_dir,
    ) {
        Ok(cfg) => cfg,
        Err(message) => {
            prompt.note(&format!("gev: {message}"));
            return 1;
        }
    };
    let captured = Profile {
        name: name.to_string(),
        provider: Some(cfg.provider_name.clone()),
        model: if cfg.model.is_empty() {
            None
        } else {
            Some(cfg.model.clone())
        },
        system_prompt_extra: Some(cfg.system_prompt_extra.clone()),
        context_policy: Some(cfg.context_policy),
        max_inline_output_bytes: Some(cfg.max_inline_output_bytes),
        max_inline_output_lines: Some(cfg.max_inline_output_lines),
        max_parallel_shell_calls: Some(cfg.max_parallel_shell_calls),
        checkpoint_activation_percent: Some(cfg.checkpoint_activation_percent),
        checkpoint_interval_rounds: Some(cfg.checkpoint_interval_rounds),
        collapse_trigger_percent: Some(cfg.collapse_trigger_percent),
        collapse_target_percent: Some(cfg.collapse_target_percent),
        collapse_protect_recent_segments: Some(cfg.collapse_protect_recent_segments),
        reasoning_lines: Some(cfg.reasoning_lines),
        reasoning_keep: Some(cfg.reasoning_keep),
        turn_summary: Some(cfg.turn_summary),
        session_active_time: Some(cfg.session_active_time),
        session_active_time_rounds: Some(cfg.session_active_time_rounds),
        wall_clock_timestamp: Some(cfg.wall_clock_timestamp),
        wall_clock_timestamp_rounds: Some(cfg.wall_clock_timestamp_rounds),
        shell_timeout_seconds: Some(cfg.shell_timeout_seconds),
        turn_timeout_s: Some(cfg.turn_timeout_s),
        shell_env_allow: Some(cfg.shell_env_allow.clone()),
        recording: Some(cfg.recording),
        schedule_tool: Some(cfg.schedule_tool),
        edit_tool: Some(cfg.edit_tool),
        edit_diff: Some(cfg.edit_diff),
        temperature: cfg.temperature,
        markdown: Some(cfg.markdown),
        quiet: Some(cfg.quiet),
        agents_md: Some(cfg.agents_md),
        textual_tool_calls: Some(cfg.textual_tool_calls_execute),
        context_management: Some(cfg.context_management),
        intelligent_tool_result_trim: Some(cfg.intelligent_tool_result_trim),
        intelligent_tool_result_trim_threshold_bytes: Some(
            cfg.intelligent_tool_result_trim_threshold_bytes,
        ),
        intelligent_tool_result_trim_bypass_extensions: Some(
            cfg.intelligent_tool_result_trim_bypass_extensions.clone(),
        ),
        intelligent_tool_result_trim_bypass_paths: Some(
            cfg.intelligent_tool_result_trim_bypass_paths.clone(),
        ),
        capabilities: cfg.capabilities,
        shell_explicit: true,
    };
    let contents = profile::render_capture(&captured, None);
    match profile::create_profile_file(profiles_dir, name, &contents) {
        Ok(path) => {
            println!(
                "gev: created profile '{name}' at {} — captured from the effective configuration ({} / {}).",
                path.display(),
                cfg.provider_name,
                if cfg.model.is_empty() { "(no model)" } else { &cfg.model }
            );
            0
        }
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            1
        }
    }
}

/// Capture a named profile's effective resolution as
/// a new frozen profile (the honest `--from`): the
/// source profile is resolved against the shared
/// provider definitions, and the RESOLVED provider,
/// model, prompt layer and policy are written
/// explicitly. A source that cannot resolve (an
/// undefined or blocked provider) refuses, as any
/// capture of an unusable configuration must.
fn capture_from_profile(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
    profiles_dir: &Path,
    name: &str,
    source_name: &str,
) -> i32 {
    let source = match profile::load_profile(profiles_dir, source_name) {
        Ok(p) => p,
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            return 1;
        }
    };
    let slice = match load_slice(prompt, state_path) {
        Ok(slice) => slice,
        Err(code) => return code,
    };
    let providers = AiProviders::load_from(ai_path);
    let cfg = match profile::resolve_profile_config(&providers, &slice, &source) {
        Ok(cfg) => cfg,
        Err(message) => {
            prompt.note(&format!("gev: {message}"));
            return 1;
        }
    };
    let captured = Profile {
        name: name.to_string(),
        provider: Some(cfg.provider_name.clone()),
        model: if cfg.model.is_empty() {
            None
        } else {
            Some(cfg.model.clone())
        },
        system_prompt_extra: Some(cfg.system_prompt_extra.clone()),
        context_policy: Some(cfg.context_policy),
        max_inline_output_bytes: Some(cfg.max_inline_output_bytes),
        max_inline_output_lines: Some(cfg.max_inline_output_lines),
        max_parallel_shell_calls: Some(cfg.max_parallel_shell_calls),
        checkpoint_activation_percent: Some(cfg.checkpoint_activation_percent),
        checkpoint_interval_rounds: Some(cfg.checkpoint_interval_rounds),
        collapse_trigger_percent: Some(cfg.collapse_trigger_percent),
        collapse_target_percent: Some(cfg.collapse_target_percent),
        collapse_protect_recent_segments: Some(cfg.collapse_protect_recent_segments),
        reasoning_lines: Some(cfg.reasoning_lines),
        reasoning_keep: Some(cfg.reasoning_keep),
        turn_summary: Some(cfg.turn_summary),
        session_active_time: Some(cfg.session_active_time),
        session_active_time_rounds: Some(cfg.session_active_time_rounds),
        wall_clock_timestamp: Some(cfg.wall_clock_timestamp),
        wall_clock_timestamp_rounds: Some(cfg.wall_clock_timestamp_rounds),
        shell_timeout_seconds: Some(cfg.shell_timeout_seconds),
        turn_timeout_s: Some(cfg.turn_timeout_s),
        shell_env_allow: Some(cfg.shell_env_allow.clone()),
        recording: Some(cfg.recording),
        schedule_tool: Some(cfg.schedule_tool),
        edit_tool: Some(cfg.edit_tool),
        edit_diff: Some(cfg.edit_diff),
        temperature: cfg.temperature,
        markdown: Some(cfg.markdown),
        quiet: Some(cfg.quiet),
        agents_md: Some(cfg.agents_md),
        textual_tool_calls: Some(cfg.textual_tool_calls_execute),
        context_management: Some(cfg.context_management),
        intelligent_tool_result_trim: Some(cfg.intelligent_tool_result_trim),
        intelligent_tool_result_trim_threshold_bytes: Some(
            cfg.intelligent_tool_result_trim_threshold_bytes,
        ),
        intelligent_tool_result_trim_bypass_extensions: Some(
            cfg.intelligent_tool_result_trim_bypass_extensions.clone(),
        ),
        intelligent_tool_result_trim_bypass_paths: Some(
            cfg.intelligent_tool_result_trim_bypass_paths.clone(),
        ),
        capabilities: cfg.capabilities,
        shell_explicit: true,
    };
    let note = format!(
        "Captured from profile '{source_name}': the values are that profile's \
         effective resolution at capture time, written explicitly. Fields the \
         source omitted stand here at the values they resolved to."
    );
    let contents = profile::render_capture(&captured, Some(&note));
    match profile::create_profile_file(profiles_dir, name, &contents) {
        Ok(path) => {
            println!(
                "gev: created profile '{name}' at {} — captured from profile '{source_name}' ({} / {}).",
                path.display(),
                cfg.provider_name,
                if cfg.model.is_empty() { "(no model)" } else { &cfg.model }
            );
            0
        }
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            1
        }
    }
}

fn copy_profile_cmd(
    prompt: &mut dyn Prompt,
    profiles_dir: &Path,
    from: &str,
    to: &str,
) -> i32 {
    // Validate the source before duplicating it: a copy is never born
    // malformed either. An unmaterialised default copies as its empty
    // profile representation; a missing named profile refuses.
    let loaded = match profile::load_profile(profiles_dir, from) {
        Ok(profile) => profile,
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            return 1;
        }
    };
    let text = match profile::resolve_profile_path(profiles_dir, from) {
        Ok(source_path) => match std::fs::read_to_string(&source_path) {
            Ok(text) => text,
            Err(e) => {
                prompt.note(&format!("gev: profile '{from}' could not be read: {e}"));
                return 1;
            }
        },
        Err(profile::ProfileError::NotFound { .. }) if from == DEFAULT_PROFILE => {
            profile::render_profile(&loaded, None)
        }
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            return 1;
        }
    };
    // New profile writes omit the retired `need` key.
    let text = profile::edit_profile_text(&text, &Default::default());
    match profile::create_profile_file(profiles_dir, to, &text) {
        Ok(path) => {
            println!("gev: copied profile '{from}' to '{to}' at {}", path.display());
            0
        }
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            1
        }
    }
}

fn remove_profile_cmd(
    prompt: &mut dyn Prompt,
    state_path: Option<&Path>,
    profiles_dir: &Path,
    name: &str,
) -> i32 {
    let slice = load_slice(prompt, state_path).unwrap_or_default();
    if name == DEFAULT_PROFILE
        && std::fs::symlink_metadata(profile::profile_path(profiles_dir, name)).is_ok()
    {
        prompt.note(
            "gev: deleting 'default' removes only its profile file — 'default' remains \
             available as the virtual empty profile (first defined provider, its default \
             model, no prompt, default context policy) and is still selected automatically \
             when no profile is named.",
        );
        if !prompt.confirm("Delete the default profile file and continue? [y/N] ") {
            prompt.note("gev: cancelled — the default profile file was not removed.");
            return 1;
        }
    }
    match profile::remove_profile(profiles_dir, name) {
        Ok(()) => {
            if name == DEFAULT_PROFILE {
                println!(
                    "gev: removed the default profile file; 'default' remains available as the virtual empty profile."
                );
            } else {
                println!("gev: removed profile '{name}'.");
            }
            for frontend in [Frontend::Cli, Frontend::Editor] {
                if profile::assignment(&slice, frontend) == Some(name) {
                    if name == DEFAULT_PROFILE {
                        println!(
                            "gev: note: {} is assigned to 'default' — 'default' remains available as the virtual empty profile (assignments are never silently retargeted).",
                            frontend.label()
                        );
                    } else {
                        println!(
                            "gev: note: {} is assigned to '{name}' — its asks will refuse until it is assigned another profile (assignments are never silently retargeted).",
                            frontend.label()
                        );
                    }
                }
            }
            0
        }
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            1
        }
    }
}

fn assign_profile_cmd(
    prompt: &mut dyn Prompt,
    state_path: Option<&Path>,
    profiles_dir: &Path,
    name: &str,
    frontend_arg: Option<&str>,
) -> i32 {
    let frontend = match frontend_arg {
        None => Frontend::Cli,
        Some("editor") => Frontend::Editor,
        Some(other) => {
            return usage(
                prompt,
                &format!("gev profile use: unknown frontend '{other}' (expected 'editor', or omit for gev)."),
            )
        }
    };
    // The named profile must load: assigning a missing
    // or malformed profile is refused here rather than
    // at every later ask.
    if let Err(e) = profile::load_profile(profiles_dir, name) {
        prompt.note(&format!("gev: {e}"));
        return 1;
    }
    let Some(state_path) = state_path else {
        prompt.note("gev: no state file location could be resolved, so the assignment cannot be saved.");
        return 1;
    };
    let ops = [gev_ai::aistate::AiStateOp::SetProfileAssignment {
        frontend,
        name: Some(name.to_string()),
    }];
    match gev_ai::aistate::transact_state(
        state_path,
        &gev_ai::persist::TransactOpts::default(),
        &ops,
    ) {
        Ok(_) => {
            println!(
                "gev: {} now asks under profile '{name}'. Existing retained sessions keep the profile they were created under.",
                frontend.label()
            );
            0
        }
        Err(e) => {
            prompt.note(&format!("gev: the assignment could not be saved: {e}"));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn shell_setting_label_states_the_tri_state() {
        let root = gev_ai::temp::TestDir::new("gev-profile-show-shell");
        let profiles = root.join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        let ai = root.join("ai.toml");
        let store = SettingsStore::new(&profiles, &ai);
        let shell = |name: &str, text: &str| {
            std::fs::write(profiles.join(format!("{name}.toml")), text).unwrap();
            store
                .state(name)
                .unwrap()
                .into_iter()
                .find(|state| state.def.key == "capabilities.shell")
                .unwrap()
                .display
        };
        assert_eq!(shell("omitted", "provider = \"Alpha\"\n"), "on (default)");
        assert_eq!(
            shell("optout", "provider = \"Alpha\"\n[capabilities]\nshell = false\n"),
            "off (standing opt-out)"
        );
        assert_eq!(
            shell("explicit", "provider = \"Alpha\"\n[capabilities]\nshell = true\n"),
            "on"
        );
        assert!(PROFILE_HELP.contains("Shell execution is on by default"));
        assert!(!PROFILE_HELP.contains("omitted/default false"));
        std::fs::remove_dir_all(&root).ok();
    }

    struct NotePrompt {
        notes: Vec<String>,
        confirms: Vec<String>,
        confirm_answer: bool,
    }

    impl Prompt for NotePrompt {
        fn interactive(&self) -> bool {
            true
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
        fn confirm(&mut self, label: &str) -> bool {
            self.confirms.push(label.to_string());
            self.confirm_answer
        }
    }

    struct Home {
        root: gev_ai::temp::TestDir,
    }

    impl Home {
        fn new(tag: &str) -> Home {
            let root = gev_ai::temp::TestDir::new(&format!("gev-c1-cli-{tag}"));
            std::fs::create_dir_all(root.join("profiles")).unwrap();
            std::fs::write(
                root.join("ai.toml"),
                "system_prompt_extra = \"legacy prompt\"\n\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://a/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://b/v1\"\nmodel = \"b-1\"\nauth = \"none\"\n",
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
            self.run_confirm(args, false)
        }
        fn run_confirm(&self, args: &[&str], confirm_answer: bool) -> (i32, NotePrompt) {
            let (ai, state, profiles) = self.paths();
            let mut prompt = NotePrompt {
                notes: Vec::new(),
                confirms: Vec::new(),
                confirm_answer,
            };
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            let code = profile_command(
                &args,
                &mut prompt,
                Some((&ai, Some(&state), Some(&profiles))),
            );
            (code, prompt)
        }
    }

    #[test]
    fn profile_help_documents_shell_capability_and_agent_override() {
        assert!(PROFILE_HELP.contains("Shell execution is on by default"), "{PROFILE_HELP}");
        assert!(PROFILE_HELP.contains("shell = false is a standing"), "{PROFILE_HELP}");
        assert!(PROFILE_HELP.contains("gev --no-shell"), "{PROFILE_HELP}");
        assert!(PROFILE_HELP.contains("-a/--agent is accepted and does nothing"), "{PROFILE_HELP}");
    }

    #[test]
    fn create_use_show_rm_flow() {
        let home = Home::new("flow");
        let (code, _) = home.run(&["create", "research"]);
        assert_eq!(code, 0);
        let (code, _) = home.run(&["create", "research"]);
        assert_eq!(code, 1, "second create refuses (already exists)");
        let (code, _) = home.run(&["use", "research"]);
        assert_eq!(code, 0);
        let slice = gev_ai::aistate::load_from_path(&home.paths().1);
        assert_eq!(slice.profile_cli.as_deref(), Some("research"));
        // Assigning a missing profile refuses up front.
        let (code, _) = home.run(&["use", "ghost"]);
        assert_eq!(code, 1);
        let (code, _) = home.run(&["show", "research"]);
        assert_eq!(code, 0);
        let (code, _) = home.run(&["rm", "research"]);
        assert_eq!(code, 0);
        // The assignment now dangles — resolution refuses
        // (D4), it does not fall back.
        let (code, _) = home.run(&["show", "research"]);
        assert_eq!(code, 1);
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn capture_freezes_the_default_prompt_without_a_stale_disclosure() {
        let home = Home::new("capture");
        let (code, _) = home.run(&["create", "snap", "--from-effective"]);
        assert_eq!(code, 0);
        let text = std::fs::read_to_string(home.paths().2.join("snap.toml")).unwrap();
        // Resolved values are captured explicitly...
        assert!(text.contains("provider = \"Alpha\""), "{text}");
        assert!(text.contains("system_prompt_extra = \"legacy prompt\""), "{text}");
        // The default CLI now applies the same prompt layer,
        // so no CLI-difference disclosure is emitted.
        assert!(!text.contains("do not apply it"), "{text}");
        let loaded = profile::load_profile(&home.paths().2, "snap").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Alpha"));
        assert_eq!(loaded.system_prompt_extra.as_deref(), Some("legacy prompt"));
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn copy_and_default_name_are_ordinary() {
        let home = Home::new("copy");
        assert_eq!(home.run(&["create", "default"]).0, 0);
        assert_eq!(home.run(&["create", "one"]).0, 0);
        assert_eq!(home.run(&["copy", "one", "two"]).0, 0);
        assert_eq!(home.run(&["create", "default"]).0, 1);
        let (code, prompt) = home.run_confirm(&["rm", "default"], true);
        assert_eq!(code, 0);
        assert_eq!(prompt.confirms.len(), 1, "default deletion asks to continue");
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn rm_default_warns_truthfully_and_requires_confirmation() {
        let home = Home::new("rm-default");
        assert_eq!(home.run(&["create", "default"]).0, 0);
        let default_file = home.paths().2.join("default.toml");
        assert!(default_file.exists());
        // The one-time migration runs before removal; deleting the file
        // afterwards must not resurrect the migrated legacy prompt.
        let migrated = profile::load_profile(&home.paths().2, "default").unwrap();
        assert_eq!(migrated.system_prompt_extra.as_deref(), Some("legacy prompt"));
        std::fs::write(home.paths().1, "profile_cli = \"default\"\n").unwrap();

        let (code, declined) = home.run_confirm(&["rm", "default"], false);
        assert_eq!(code, 1, "declining leaves the profile file in place");
        assert!(default_file.exists());
        assert_eq!(declined.confirms.len(), 1, "default removal asks to continue");
        let warning = declined.notes.join("\n");
        assert!(
            warning.contains("virtual empty") && warning.contains("default"),
            "the warning says default remains as the virtual empty profile: {warning}"
        );

        let (code, accepted) = home.run_confirm(&["rm", "default"], true);
        assert_eq!(code, 0, "confirming removes the file: {:?}", accepted.notes);
        assert!(!default_file.exists());
        assert_eq!(accepted.confirms.len(), 1);
        assert!(
            accepted.notes.iter().any(|note| note.contains("virtual empty")),
            "the warning remains truthful for the default profile: {:?}",
            accepted.notes
        );
        let loaded = profile::load_profile(&home.paths().2, "default").unwrap();
        assert_eq!(loaded.provider, None);
        assert_eq!(loaded.system_prompt_extra, None);
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn copy_default_copies_the_migrated_default_profile_file() {
        let home = Home::new("e1-copy-default");
        assert_eq!(home.run(&["copy", "default", "three"]).0, 0);
        let loaded = profile::load_profile(&home.paths().2, "three").unwrap();
        assert_eq!(loaded.provider.as_deref(), None);
        assert_eq!(
            loaded.system_prompt_extra.as_deref(),
            Some("legacy prompt"),
            "the default profile's migrated contents were copied"
        );
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn retired_need_key_loads_and_new_writes_omit_it() {
        let home = Home::new("c2-capture");
        // A legacy source profile with the retired NEED key loads
        // (ignoring need) and new captures/copies omit that key.
        std::fs::write(
            home.paths().2.join("quiet.toml"),
            "provider = \"Alpha\"\n\n[capabilities]\nneed = false\n",
        )
        .unwrap();
        let loaded = profile::load_profile(&home.paths().2, "quiet").unwrap();
        assert!(!loaded.capabilities.shell);
        assert!(!loaded.shell_explicit, "only the retired key was present");
        assert_eq!(home.run(&["create", "snap", "--from", "quiet"]).0, 0);
        let text = std::fs::read_to_string(home.paths().2.join("snap.toml")).unwrap();
        assert!(!text.contains("need"), "new capture omits retired key: {text}");
        assert!(
            text.contains("[capabilities]\nshell = true\n"),
            "an omitted shell captures its resolved shell-on value: {text}"
        );
        assert!(
            profile::load_profile(&home.paths().2, "snap")
                .unwrap()
                .capabilities
                .shell
        );
        // A raw copy also retires the key on write.
        assert_eq!(home.run(&["copy", "quiet", "quiet2"]).0, 0);
        let text = std::fs::read_to_string(home.paths().2.join("quiet2.toml")).unwrap();
        assert!(!text.contains("need"), "new copy omits retired key: {text}");
        // Capturing the effective default configuration writes shell
        // explicitly at its resolved value.
        assert_eq!(home.run(&["create", "eff", "--from-effective"]).0, 0);
        let loaded = profile::load_profile(&home.paths().2, "eff").unwrap();
        assert!(loaded.capabilities.shell, "shell is on by default");
        let text = std::fs::read_to_string(home.paths().2.join("eff.toml")).unwrap();
        assert!(text.contains("[capabilities]\nshell = true\n"), "{text}");
        assert!(!text.contains("need"), "{text}");
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn e1_from_an_empty_profile_captures_effective_values() {
        // E1: `--from` a profile that omits every
        // field must write the values those fields
        // RESOLVE to — not `provider = ""` under a
        // frozen-snapshot header while the result
        // keeps resolving dynamically.
        let home = Home::new("e1-from-empty");
        assert_eq!(home.run(&["create", "blank"]).0, 0);
        assert_eq!(home.run(&["create", "snap", "--from", "blank"]).0, 0);
        let text = std::fs::read_to_string(home.paths().2.join("snap.toml")).unwrap();
        assert!(text.contains("provider = \"Alpha\""), "{text}");
        assert!(text.contains("model = \"a-1\""), "{text}");
        assert!(!text.contains("provider = \"\""), "{text}");
        let loaded = profile::load_profile(&home.paths().2, "snap").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Alpha"));
        assert_eq!(loaded.model.as_deref(), Some("a-1"));
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn e1_from_default_omitted_shell_captures_shell_on() {
        let home = Home::new("e1-from-default-shell");
        // Migration creates default.toml with the legacy prompt but no
        // capabilities section. `--from default` must capture the
        // resolved shell-on value, never freeze shell=false.
        assert_eq!(home.run(&["create", "snap", "--from", "default"]).0, 0);
        let text = std::fs::read_to_string(home.paths().2.join("snap.toml")).unwrap();
        assert!(text.contains("[capabilities]\nshell = true\n"), "{text}");
        let loaded = profile::load_profile(&home.paths().2, "snap").unwrap();
        assert!(loaded.capabilities.shell);
        assert!(loaded.shell_explicit);
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn e1_from_explicit_shell_off_profile_preserves_shell_off() {
        let home = Home::new("e1-from-explicit-shell-off");
        std::fs::write(
            home.paths().2.join("quiet.toml"),
            "provider = \"Alpha\"\n[capabilities]\nshell = false\n",
        )
        .unwrap();
        assert_eq!(home.run(&["create", "snap", "--from", "quiet"]).0, 0);
        let text = std::fs::read_to_string(home.paths().2.join("snap.toml")).unwrap();
        assert!(text.contains("[capabilities]\nshell = false\n"), "{text}");
        let loaded = profile::load_profile(&home.paths().2, "snap").unwrap();
        assert!(!loaded.capabilities.shell);
        assert!(loaded.shell_explicit);
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn capture_and_show_carry_context_management_mode() {
        let home = Home::new("context-management");
        std::fs::write(
            home.paths().2.join("quiet.toml"),
            "provider = \"Alpha\"\ncontext_management = \"off\"\n",
        )
        .unwrap();
        assert_eq!(home.run(&["show", "quiet"]).0, 0);
        assert_eq!(home.run(&["create", "snap", "--from", "quiet"]).0, 0);
        let loaded = profile::load_profile(&home.paths().2, "snap").unwrap();
        assert_eq!(
            loaded.context_management,
            Some(gev_ai::client::ContextManagement::Off)
        );
        let text = std::fs::read_to_string(home.paths().2.join("snap.toml")).unwrap();
        assert!(text.contains("context_management = \"off\""), "{text}");

        assert_eq!(home.run(&["create", "eff", "--from-effective"]).0, 0);
        let loaded = profile::load_profile(&home.paths().2, "eff").unwrap();
        assert_eq!(
            loaded.context_management,
            Some(gev_ai::client::ContextManagement::Checkpoint)
        );
        let text = std::fs::read_to_string(home.paths().2.join("eff.toml")).unwrap();
        assert!(
            text.contains("context_management = \"checkpoint\""),
            "{text}"
        );
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn capture_and_show_carry_collapse_tail_protection() {
        let home = Home::new("collapse-tail-protection");
        std::fs::write(
            home.paths().2.join("tail.toml"),
            "provider = \"Alpha\"\ncollapse_protect_recent_segments = 2\n",
        )
        .unwrap();
        assert_eq!(home.run(&["show", "tail"]).0, 0);
        assert_eq!(home.run(&["create", "snap", "--from", "tail"]).0, 0);
        let loaded = profile::load_profile(&home.paths().2, "snap").unwrap();
        assert_eq!(loaded.collapse_protect_recent_segments, Some(2));
        let text = std::fs::read_to_string(home.paths().2.join("snap.toml")).unwrap();
        assert!(text.contains("collapse_protect_recent_segments = 2"), "{text}");

        assert_eq!(home.run(&["create", "eff", "--from-effective"]).0, 0);
        let loaded = profile::load_profile(&home.paths().2, "eff").unwrap();
        assert_eq!(loaded.collapse_protect_recent_segments, Some(1));
        let text = std::fs::read_to_string(home.paths().2.join("eff.toml")).unwrap();
        assert!(text.contains("collapse_protect_recent_segments = 1"), "{text}");

        assert_eq!(home.run(&["create", "templ"]).0, 0);
        let text = std::fs::read_to_string(home.paths().2.join("templ.toml")).unwrap();
        assert!(
            text.contains("# collapse_protect_recent_segments = 1"),
            "{text}"
        );
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn capture_and_show_carry_tool_result_trim_settings() {
        let home = Home::new("tool-result-trim");
        std::fs::write(
            home.paths().2.join("quiet.toml"),
            "provider = \"Alpha\"\nintelligent_tool_result_trim = \"off\"\nintelligent_tool_result_trim_threshold_bytes = 2048\nintelligent_tool_result_trim_bypass_extensions = \".md,.toml\"\nintelligent_tool_result_trim_bypass_paths = \"docs/A9-PLAN.md,AGENTS.md\"\n",
        )
        .unwrap();
        assert_eq!(home.run(&["show", "quiet"]).0, 0);
        assert_eq!(home.run(&["create", "snap", "--from", "quiet"]).0, 0);
        let loaded = profile::load_profile(&home.paths().2, "snap").unwrap();
        assert_eq!(
            loaded.intelligent_tool_result_trim,
            Some(gev_ai::client::IntelligentToolResultTrim::Off)
        );
        assert_eq!(loaded.intelligent_tool_result_trim_threshold_bytes, Some(2048));
        assert_eq!(
            loaded.intelligent_tool_result_trim_bypass_extensions,
            Some(vec![".md".to_string(), ".toml".to_string()])
        );
        assert_eq!(
            loaded.intelligent_tool_result_trim_bypass_paths,
            Some(vec!["docs/A9-PLAN.md".to_string(), "AGENTS.md".to_string()])
        );
        let text = std::fs::read_to_string(home.paths().2.join("snap.toml")).unwrap();
        assert!(text.contains("intelligent_tool_result_trim = \"off\""), "{text}");
        assert!(
            text.contains("intelligent_tool_result_trim_threshold_bytes = 2048"),
            "{text}"
        );
        assert!(
            text.contains("intelligent_tool_result_trim_bypass_extensions = \".md,.toml\""),
            "{text}"
        );
        assert!(
            text.contains(
                "intelligent_tool_result_trim_bypass_paths = \"docs/A9-PLAN.md,AGENTS.md\""
            ),
            "{text}"
        );

        assert_eq!(home.run(&["create", "eff", "--from-effective"]).0, 0);
        let loaded = profile::load_profile(&home.paths().2, "eff").unwrap();
        assert_eq!(
            loaded.intelligent_tool_result_trim,
            Some(gev_ai::client::IntelligentToolResultTrim::On)
        );
        assert_eq!(loaded.intelligent_tool_result_trim_threshold_bytes, Some(8192));
        assert_eq!(
            loaded.intelligent_tool_result_trim_bypass_extensions,
            Some(Vec::new())
        );
        assert_eq!(loaded.intelligent_tool_result_trim_bypass_paths, Some(Vec::new()));
        let text = std::fs::read_to_string(home.paths().2.join("eff.toml")).unwrap();
        assert!(text.contains("intelligent_tool_result_trim = \"on\""), "{text}");
        assert!(
            text.contains("intelligent_tool_result_trim_threshold_bytes = 8192"),
            "{text}"
        );
        assert!(
            text.contains("intelligent_tool_result_trim_bypass_extensions = \"\""),
            "{text}"
        );
        assert!(
            text.contains("intelligent_tool_result_trim_bypass_paths = \"\""),
            "{text}"
        );
        std::fs::remove_dir_all(&home.root).ok();
    }

}

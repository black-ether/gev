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
are shared and stay under `gev model`. The built-in 'default' profile is
gev's historical behavior and has no file.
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
            copy_profile_cmd(prompt, ai_path, state_path, profiles_dir, &args[1], &args[2])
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
        // No resolvable config root: only the built-in exists.
        println!("  default (built-in)");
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
            ProfileEntry::Builtin => println!("  default (built-in)"),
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

/// How `profile show` names the shell setting: the tri-state as
/// written, with the omitted case stating the on-by-default rule
/// instead of reading as disabled.
fn shell_setting_label(profile: &Profile) -> &'static str {
    match (profile.shell_explicit, profile.capabilities.shell) {
        (true, true) => "enabled",
        (true, false) => "disabled (standing opt-out)",
        (false, _) => "enabled (default; omitted)",
    }
}

fn show_profile(
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
    profiles_dir: &Path,
    name: &str,
) -> i32 {
    let loaded = match profile::load_profile(profiles_dir, name) {
        Ok(p) => p,
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            return 1;
        }
    };
    if loaded.is_default() {
        println!("profile 'default' (built-in — gev's historical behavior, no file)");
    } else {
        println!(
            "profile '{}' ({})",
            loaded.name,
            profile::profile_path(profiles_dir, name).display()
        );
        println!("  provider: {}", loaded.provider.as_deref().unwrap_or("(first defined provider)"));
        println!("  model: {}", loaded.model.as_deref().unwrap_or("(the provider's own default)"));
        println!(
            "  system_prompt_extra: {}",
            match &loaded.system_prompt_extra {
                Some(extra) if !extra.is_empty() => format!("{} chars", extra.chars().count()),
                _ => "(empty)".to_string(),
            }
        );
        println!(
            "  context_policy: {}",
            loaded.context_policy.map(|p| p.as_str()).unwrap_or("view (profile default)")
        );
        println!(
            "  capabilities.shell: {}",
            shell_setting_label(&loaded)
        );
        println!(
            "  max_inline_output_bytes: {}",
            loaded
                .max_inline_output_bytes
                .map(|value| value.to_string())
                .unwrap_or_else(|| "51200 (profile default)".to_string())
        );
        println!(
            "  max_inline_output_lines: {}",
            loaded
                .max_inline_output_lines
                .map(|value| value.to_string())
                .unwrap_or_else(|| "2000 (profile default)".to_string())
        );
        println!(
            "  max_parallel_shell_calls: {}",
            loaded
                .max_parallel_shell_calls
                .map(|value| value.to_string())
                .unwrap_or_else(|| "10 (profile default)".to_string())
        );
        println!(
            "  checkpoint_activation_percent: {}",
            loaded
                .checkpoint_activation_percent
                .map(|value| value.to_string())
                .unwrap_or_else(|| "7 (profile default)".to_string())
        );
        println!(
            "  checkpoint_interval_rounds: {}",
            loaded
                .checkpoint_interval_rounds
                .map(|value| value.to_string())
                .unwrap_or_else(|| "5 (profile default)".to_string())
        );
        println!(
            "  collapse_trigger_percent: {}",
            loaded
                .collapse_trigger_percent
                .map(|value| value.to_string())
                .unwrap_or_else(|| "50 (profile default)".to_string())
        );
        println!(
            "  collapse_target_percent: {}",
            loaded
                .collapse_target_percent
                .map(|value| value.to_string())
                .unwrap_or_else(|| "40 (profile default)".to_string())
        );
        println!(
            "  collapse_protect_recent_segments: {}",
            loaded
                .collapse_protect_recent_segments
                .map(|value| value.to_string())
                .unwrap_or_else(|| "1 (profile default)".to_string())
        );
        println!(
            "  reasoning_lines: {}",
            loaded
                .reasoning_lines
                .map(|value| value.to_string())
                .unwrap_or_else(|| "0 (profile default)".to_string())
        );
        println!(
            "  textual_tool_calls: {}",
            match loaded.textual_tool_calls {
                Some(true) => "execute",
                Some(false) => "off",
                None => "off (profile default)",
            }
        );
        println!(
            "  context_management: {}",
            loaded
                .context_management
                .map(|mode| mode.as_str())
                .unwrap_or("checkpoint (profile default)")
        );
        println!(
            "  intelligent_tool_result_trim: {}",
            loaded
                .intelligent_tool_result_trim
                .map(|mode| mode.as_str())
                .unwrap_or("on (profile default)")
        );
        println!(
            "  intelligent_tool_result_trim_threshold_bytes: {}",
            loaded
                .intelligent_tool_result_trim_threshold_bytes
                .map(|value| value.to_string())
                .unwrap_or_else(|| "8192 (profile default)".to_string())
        );
        println!(
            "  intelligent_tool_result_trim_bypass_extensions: {}",
            loaded
                .intelligent_tool_result_trim_bypass_extensions
                .as_ref()
                .map(|entries| entries.join(","))
                .unwrap_or_else(|| "(profile default: empty)".to_string())
        );
        println!(
            "  intelligent_tool_result_trim_bypass_paths: {}",
            loaded
                .intelligent_tool_result_trim_bypass_paths
                .as_ref()
                .map(|entries| entries.join(","))
                .unwrap_or_else(|| "(profile default: empty)".to_string())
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
                    // CLI asks default shell on; only an explicit
                    // profile opt-out disables it (prepare::
                    // resolve_selection applies the same rule).
                    if loaded.shell_explicit && !cfg.capabilities.shell {
                        "disabled"
                    } else {
                        "enabled"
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
    if name == DEFAULT_PROFILE {
        prompt.note("gev: 'default' is the built-in profile and cannot be created.");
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
            if other == DEFAULT_PROFILE {
                return capture_effective(prompt, ai_path, state_path, profiles_dir, name);
            }
            // E1: a capture writes the source's
            // EFFECTIVE values, frozen — never its
            // raw omissions. Rendering the source's
            // fields directly wrote `provider = ""`
            // for an omitted provider under a header
            // claiming a frozen snapshot, while the
            // result still resolved dynamically to
            // whatever provider was first defined.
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
    let source_is_default = cfg.profile_name == DEFAULT_PROFILE;
    // C1.2 disclosure: under the default profile the
    // CLI never applies system_prompt_extra to its
    // asks (the legacy pin), while a named profile
    // applies it in both hosts. Capturing a non-empty
    // prompt from the default profile therefore
    // CHANGES CLI wire behavior under the new profile;
    // say so.
    let disclosure = if source_is_default && !cfg.system_prompt_extra.is_empty() {
        Some(
            "Note: this capture carries a system_prompt_extra. Under the default \
             profile, gev's CLI asks do not apply it (only gev-editor does); under \
             this named profile it WILL apply in both gev and gev-editor. The \
             captured values are the resolved configuration — CLI behavior under \
             the new profile differs in exactly this respect."
                .to_string(),
        )
    } else {
        None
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
    let contents = profile::render_capture(&captured, disclosure.as_deref());
    match profile::create_profile_file(profiles_dir, name, &contents) {
        Ok(path) => {
            println!(
                "gev: created profile '{name}' at {} — captured from the effective configuration ({} / {}).",
                path.display(),
                cfg.provider_name,
                if cfg.model.is_empty() { "(no model)" } else { &cfg.model }
            );
            if let Some(note) = &disclosure {
                println!("gev: {note}");
            }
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
    ai_path: &Path,
    state_path: Option<&Path>,
    profiles_dir: &Path,
    from: &str,
    to: &str,
) -> i32 {
    if from == DEFAULT_PROFILE {
        // §9.6 as contracted (E1): copying FROM the
        // built-in default IS the capture — the
        // effective configuration under the default
        // regime, frozen into the new profile (with
        // the C1.2 disclosure when it applies).
        return capture_effective(prompt, ai_path, state_path, profiles_dir, to);
    }
    let source_path = match profile::resolve_profile_path(profiles_dir, from) {
        Ok(path) => path,
        Err(e) => {
            prompt.note(&format!("gev: {e}"));
            return 1;
        }
    };
    // Validate the source before duplicating it: a copy
    // is never born malformed either.
    if let Err(e) = profile::load_profile(profiles_dir, from) {
        prompt.note(&format!("gev: {e}"));
        return 1;
    }
    let text = match std::fs::read_to_string(&source_path) {
        Ok(text) => text,
        Err(e) => {
            prompt.note(&format!("gev: profile '{from}' could not be read: {e}"));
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
    match profile::remove_profile(profiles_dir, name) {
        Ok(()) => {
            println!("gev: removed profile '{name}'.");
            for frontend in [Frontend::Cli, Frontend::Editor] {
                if profile::assignment(&slice, frontend) == Some(name) {
                    println!(
                        "gev: note: {} is assigned to '{name}' — its asks will refuse until it is assigned another profile (assignments are never silently retargeted).",
                        frontend.label()
                    );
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
        let mut profile = Profile::builtin_default();
        assert_eq!(shell_setting_label(&profile), "enabled (default; omitted)");
        profile.shell_explicit = true;
        profile.capabilities.shell = false;
        assert_eq!(shell_setting_label(&profile), "disabled (standing opt-out)");
        profile.capabilities.shell = true;
        assert_eq!(shell_setting_label(&profile), "enabled");
        assert!(PROFILE_HELP.contains("Shell execution is on by default"));
        assert!(!PROFILE_HELP.contains("omitted/default false"));
    }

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
            let (ai, state, profiles) = self.paths();
            let mut prompt = NotePrompt { notes: Vec::new() };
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
    fn capture_discloses_the_cli_prompt_difference() {
        let home = Home::new("capture");
        let (code, _) = home.run(&["create", "snap", "--from-effective"]);
        assert_eq!(code, 0);
        let text = std::fs::read_to_string(home.paths().2.join("snap.toml")).unwrap();
        // Resolved values are captured explicitly...
        assert!(text.contains("provider = \"Alpha\""), "{text}");
        assert!(text.contains("system_prompt_extra = \"legacy prompt\""), "{text}");
        // ...and the C1.2 disclosure rides in the file:
        // under default the CLI does not apply the
        // prompt; under this profile it will.
        assert!(text.contains("do not apply it"), "{text}");
        let loaded = profile::load_profile(&home.paths().2, "snap").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Alpha"));
        assert_eq!(loaded.system_prompt_extra.as_deref(), Some("legacy prompt"));
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn copy_and_reserved_names() {
        let home = Home::new("copy");
        assert_eq!(home.run(&["create", "one"]).0, 0);
        assert_eq!(home.run(&["copy", "one", "two"]).0, 0);
        assert_eq!(home.run(&["create", "default"]).0, 1);
        assert_eq!(home.run(&["rm", "default"]).0, 1);
        std::fs::remove_dir_all(&home.root).ok();
    }

    #[test]
    fn e1_copy_default_is_the_capture() {
        // §9.6 as contracted (E1): `copy default`
        // captures the effective configuration —
        // it does not refuse with a pointer.
        let home = Home::new("e1-copy-default");
        assert_eq!(home.run(&["copy", "default", "three"]).0, 0);
        let loaded = profile::load_profile(&home.paths().2, "three").unwrap();
        assert_eq!(loaded.provider.as_deref(), Some("Alpha"));
        assert_eq!(
            loaded.system_prompt_extra.as_deref(),
            Some("legacy prompt"),
            "the capture froze the effective values"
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
        assert_eq!(home.run(&["create", "snap", "--from", "quiet"]).0, 0);
        let text = std::fs::read_to_string(home.paths().2.join("snap.toml")).unwrap();
        assert!(!text.contains("need"), "new capture omits retired key: {text}");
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

//! The local slash-command registry for the AI
//! chat input (C3.1): a static table of the
//! editor's local commands, deterministic
//! case-insensitive search over it, and strict
//! exact resolution for execution.
//!
//! This module is deliberately UI-independent: no
//! Ratatui, no editor state, no provider transport,
//! no configuration persistence. The editor's AI
//! panel owns rendering, input handling and
//! dispatch into the application operations each
//! command names; this module only knows names,
//! descriptions and matching. It lives in the
//! editor crate (not gev-ai: no command-palette
//! machinery belongs in the shared engine) and is
//! shaped so another frontend (gevh, eventually)
//! could consume the same registry and matching
//! without a new crate.
//!
//! Search is permissive; execution is strict.
//! `search` ranks partial queries for discovery,
//! but only `resolve` — a whole-token exact match
//! against a canonical path or a registered alias —
//! may execute a command.

/// A local command's identity. Dispatch in the
/// editor matches on this, never on the typed text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandId {
    /// Open the existing model selector.
    Model,
    /// Open the existing provider selector.
    Provider,
    /// Reset the conversation (the existing
    /// conversation-reset operation).
    Clear,
    /// Open the inline settings view (C3.2).
    Settings,
    /// Settings: the editor's profile assignment.
    SettingsProfile,
    /// Settings: provider (opens the existing
    /// provider selector, focused from settings).
    SettingsProvider,
    /// Settings: model (opens the existing model
    /// selector, focused from settings).
    SettingsModel,
    /// Settings: the bound profile's context policy.
    SettingsContext,
    /// Settings: the bound profile's NEED capability.
    SettingsNeed,
    /// Settings: the bound profile's system prompt
    /// extra.
    SettingsPrompt,
    /// Settings: the editor theme preset.
    SettingsTheme,
    /// Settings: compact mode.
    SettingsCompact,
    /// Settings: the AI panel chrome bar on/off.
    SettingsChrome,
    /// Settings: the Git repository bar on/off.
    SettingsGit,
    /// Settings: the full-viewport keyboard shortcut
    /// grid (C3.3B).
    SettingsKeyboard,
}

/// One registered command: its canonical path
/// (with leading slash; nested paths allowed, e.g.
/// `/settings/ai/need`), any explicit aliases
/// (also full tokens with leading slash), and a
/// one-line description. The description is
/// internal: discovery searches it, but suggestion
/// rows display the canonical path only (C3.2 UX
/// revision — there is no `/help` command; the
/// searchable suggestion list itself is the
/// command discovery surface).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSpec {
    pub id: CommandId,
    pub path: &'static str,
    pub aliases: &'static [&'static str],
    pub description: &'static str,
    /// Whether executing the command destroys
    /// state (E1 corrective round, Jojo's ruling):
    /// a destructive command may not run from an
    /// automatically highlighted partial match —
    /// the panel requires an exact token, explicit
    /// navigation, or Tab completion first.
    pub destructive: bool,
}

/// The production registry, in display order.
/// Exactly the commands whose operations exist —
/// every settings command below opens the inline
/// settings view (C3.2) focused on a functional
/// setting; no placeholders.
pub static REGISTRY: &[CommandSpec] = &[
    CommandSpec {
        id: CommandId::Model,
        path: "/model",
        aliases: &[],
        description: "choose the model (opens the model selector)",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::Provider,
        path: "/provider",
        aliases: &[],
        description: "choose the provider (opens the provider selector)",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::Clear,
        path: "/clear",
        aliases: &[],
        description: "reset the conversation (history, target and profile binding)",
        destructive: true,
    },
    CommandSpec {
        id: CommandId::Settings,
        path: "/settings",
        aliases: &[],
        description: "open the inline settings view",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::SettingsProfile,
        path: "/settings/ai/profile",
        aliases: &[],
        description: "settings: the profile assigned to the editor (next conversation)",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::SettingsProvider,
        path: "/settings/ai/provider",
        aliases: &[],
        description: "settings: choose the provider (opens the provider selector)",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::SettingsModel,
        path: "/settings/ai/model",
        aliases: &[],
        description: "settings: choose the model (opens the model selector)",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::SettingsContext,
        path: "/settings/ai/context",
        aliases: &[],
        description: "settings: the profile's context policy (view / folded / full)",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::SettingsNeed,
        path: "/settings/ai/need",
        aliases: &[],
        description: "settings: the profile's NEED retrieval capability",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::SettingsPrompt,
        path: "/settings/ai/prompt",
        aliases: &[],
        description: "settings: the profile's extra system prompt",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::SettingsTheme,
        path: "/settings/ui/theme",
        aliases: &[],
        description: "settings: the editor theme preset",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::SettingsCompact,
        path: "/settings/ui/compact",
        aliases: &[],
        description: "settings: compact mode on/off",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::SettingsChrome,
        path: "/settings/ui/chrome",
        aliases: &[],
        description: "settings: chrome bar visibility on/off",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::SettingsGit,
        path: "/settings/ui/git",
        aliases: &[],
        description: "settings: git repository bar visibility on/off",
        destructive: false,
    },
    CommandSpec {
        id: CommandId::SettingsKeyboard,
        path: "/settings/keyboard",
        aliases: &[],
        description: "settings: keyboard shortcut grid",
        destructive: false,
    },
];

/// Validate a registry: every matchable name
/// (canonical paths and aliases, case-insensitive)
/// must belong to exactly one command — a name
/// claimed twice would make `resolve` silently
/// shadow one command behind the other (C3.2,
/// C3.1's deferred registry-growth concern).
/// Returns one problem string per collision; an
/// empty result means the registry is sound. The
/// production registry is pinned collision-free
/// by this module's tests.
pub fn registry_problems(specs: &[CommandSpec]) -> Vec<String> {
    let mut seen: Vec<(String, &str)> = Vec::new();
    let mut problems = Vec::new();
    for spec in specs {
        for name in names(spec) {
            if let Some((_, owner)) = seen.iter().find(|(n, _)| *n == name) {
                problems.push(format!(
                    "'/{name}' is claimed by both {owner} and {}",
                    spec.path
                ));
            } else {
                seen.push((name, spec.path));
            }
        }
    }
    problems
}

/// A spec's matchable names, canonical path first,
/// each without its single leading slash and
/// lowercased.
fn names(spec: &CommandSpec) -> Vec<String> {
    let mut out = Vec::with_capacity(spec.aliases.len() + 1);
    out.push(
        spec.path
            .strip_prefix('/')
            .unwrap_or(spec.path)
            .to_lowercase(),
    );
    for a in spec.aliases {
        out.push(a.strip_prefix('/').unwrap_or(a).to_lowercase());
    }
    out
}

/// The best (lowest) rank at which `spec` matches
/// the already-lowercased `query` (the typed text
/// after the leading slash), or `None`:
///
/// 1. exact canonical or alias match;
/// 2. canonical or alias prefix match;
/// 3. nested path-segment match — a proper suffix
///    of the canonical path starting at a segment
///    boundary starts with the query (`need` and
///    `ai/need` both discover
///    `settings/ai/need`);
/// 4. any other substring match over the canonical
///    path, an alias, or the description.
fn rank(spec: &CommandSpec, query: &str) -> Option<u8> {
    let ns = names(spec);
    if ns.iter().any(|n| n == query) {
        return Some(1);
    }
    if ns.iter().any(|n| n.starts_with(query)) {
        return Some(2);
    }
    let path = &ns[0];
    for (i, _) in path.match_indices('/') {
        if path[i + 1..].starts_with(query) {
            return Some(3);
        }
    }
    if ns.iter().any(|n| n.contains(query))
        || spec.description.to_lowercase().contains(query)
    {
        return Some(4);
    }
    None
}

/// Search `specs` for `query` (the typed text
/// after the leading slash; may be empty).
/// Deterministic and case-insensitive: results
/// are bucketed by rank (see `rank`), and within
/// a rank they keep registry order — the sort is
/// stable and the ranking total, so the same
/// query always yields the same list.
///
/// The bare-slash rule (C3.2 UX revision): an
/// EMPTY query lists only the top-level commands
/// (canonical paths with a single segment, e.g.
/// `/settings`, `/model`). Nested commands surface
/// only under a non-empty query — a final-segment
/// query (`need`), a description keyword, or a
/// partial canonical-path prefix (`settings/ui`)
/// all search the full registry with the usual
/// ranking.
pub fn search_in<'a>(specs: &'a [CommandSpec], query: &str) -> Vec<&'a CommandSpec> {
    if query.is_empty() {
        return specs
            .iter()
            .filter(|s| !s.path[1..].contains('/'))
            .collect();
    }
    // A malformed query never discovers anything
    // (C3.2): a leading slash (the caller strips
    // exactly one) or an empty interior segment
    // (`//`) is not a path prefix, a segment or a
    // substring of any registered name, and must
    // not substring-match its way to a command.
    // The E1 corrective round extends this to EVERY
    // empty or dot segment, mirroring `resolve_in`
    // exactly: a trailing slash (`settings/`,
    // `ai/`, `SETTINGS/`) used to prefix-match the
    // children of the intermediate path in discovery
    // while strict resolution refused the token, so
    // Enter executed the auto-highlighted first
    // child of a malformed input. Discovery and
    // execution now reject the same segment shapes.
    let q = query.to_lowercase();
    if q.split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Vec::new();
    }
    let mut hits: Vec<(u8, &CommandSpec)> = specs
        .iter()
        .filter_map(|s| rank(s, &q).map(|r| (r, s)))
        .collect();
    hits.sort_by_key(|(r, _)| *r);
    hits.into_iter().map(|(_, s)| s).collect()
}

/// Search the production registry.
pub fn search(query: &str) -> Vec<&'static CommandSpec> {
    search_in(REGISTRY, query)
}

/// Resolve a whole input token (WITH leading
/// slash) to a command: only an exact canonical
/// path or an exact registered alias resolves
/// (case-insensitively). A partial query never
/// resolves — search ranks it, execution refuses
/// it. Exactly one leading slash is required
/// (E1/B1): a missing slash, or a second slash
/// after the first, refuses — so a token search
/// shows as no-match (`//clear`) also refuses
/// here, and search and execution agree on
/// malformed tokens.
pub fn resolve_in(specs: &[CommandSpec], token: &str) -> Option<CommandId> {
    let rest = token.strip_prefix('/')?;
    if rest.starts_with('/') {
        return None;
    }
    // Malformed nested paths refuse (C3.2): an
    // empty segment (`//`, a trailing slash), or a
    // `.` / `..` segment, is not a command path —
    // it must not resolve here even if a future
    // registry entry could be read as matching it,
    // so discovery and execution stay in agreement.
    if rest.is_empty()
        || rest
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return None;
    }
    let t = rest.to_lowercase();
    specs
        .iter()
        .find(|s| names(s).iter().any(|n| *n == t))
        .map(|s| s.id)
}

/// Resolve against the production registry.
pub fn resolve(token: &str) -> Option<CommandId> {
    resolve_in(REGISTRY, token)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test-only registry with a nested path and
    /// aliases: production registers neither, but
    /// the matching contract must cover both. The
    /// ids below are placeholders — the paths,
    /// aliases and descriptions are what the
    /// matching tests exercise.
    static TEST_REGISTRY: &[CommandSpec] = &[
        CommandSpec {
            id: CommandId::Settings,
            path: "/help",
            aliases: &["/h"],
            description: "list the local commands",
            destructive: false,
        },
        CommandSpec {
            id: CommandId::Model,
            path: "/settings/ai/model",
            aliases: &[],
            description: "choose the model",
            destructive: false,
        },
        CommandSpec {
            id: CommandId::Provider,
            path: "/settings/ai/provider",
            aliases: &["/backend"],
            description: "choose the provider",
            destructive: false,
        },
        CommandSpec {
            id: CommandId::Clear,
            path: "/settings/ai/need",
            aliases: &[],
            description: "toggle NEED retrieval",
            destructive: false,
        },
    ];

    fn paths(hits: Vec<&CommandSpec>) -> Vec<&'static str> {
        hits.into_iter().map(|s| s.path).collect()
    }

    #[test]
    fn exact_canonical_and_alias_resolution() {
        assert_eq!(resolve_in(TEST_REGISTRY, "/help"), Some(CommandId::Settings));
        assert_eq!(resolve_in(TEST_REGISTRY, "/h"), Some(CommandId::Settings));
        assert_eq!(
            resolve_in(TEST_REGISTRY, "/settings/ai/need"),
            Some(CommandId::Clear)
        );
        assert_eq!(
            resolve_in(TEST_REGISTRY, "/backend"),
            Some(CommandId::Provider)
        );
        // Case-insensitive, but the whole token only.
        assert_eq!(resolve_in(TEST_REGISTRY, "/HELP"), Some(CommandId::Settings));
        assert_eq!(resolve_in(TEST_REGISTRY, "/hel"), None);
        assert_eq!(resolve_in(TEST_REGISTRY, "/need"), None);
        assert_eq!(resolve_in(TEST_REGISTRY, "/settings"), None);
        assert_eq!(resolve_in(TEST_REGISTRY, "/nope"), None);
        assert_eq!(resolve_in(TEST_REGISTRY, ""), None);
    }

    #[test]
    fn malformed_tokens_do_not_resolve() {
        // Exactly one leading slash is required
        // (E1/B1): a missing slash and repeated
        // slashes refuse, so search (which shows
        // `//clear` as no-match) and execution
        // agree on malformed tokens.
        assert_eq!(resolve_in(TEST_REGISTRY, "help"), None);
        assert_eq!(resolve_in(TEST_REGISTRY, "//help"), None);
        assert_eq!(resolve_in(TEST_REGISTRY, "///help"), None);
        assert_eq!(resolve_in(TEST_REGISTRY, "//h"), None);
        assert_eq!(resolve_in(TEST_REGISTRY, "////settings/ai/need"), None);
        assert_eq!(resolve_in(TEST_REGISTRY, "/"), None);
        assert_eq!(resolve("/clear"), Some(CommandId::Clear));
        assert_eq!(resolve("//clear"), None);
        assert_eq!(resolve("///clear"), None);
        assert_eq!(resolve("clear"), None);
    }

    #[test]
    fn production_registry_resolves_its_top_level_commands() {
        // `/help` is NOT a command (C3.2 UX
        // revision): the searchable suggestion list
        // itself is the discovery surface, so the
        // token falls to the unknown-command route.
        assert_eq!(resolve("/help"), None);
        assert_eq!(resolve("/model"), Some(CommandId::Model));
        assert_eq!(resolve("/provider"), Some(CommandId::Provider));
        assert_eq!(resolve("/clear"), Some(CommandId::Clear));
        assert_eq!(resolve("/mod"), None);
    }

    #[test]
    fn production_registry_resolves_the_settings_hierarchy() {
        assert_eq!(resolve("/settings"), Some(CommandId::Settings));
        assert_eq!(
            resolve("/settings/ai/profile"),
            Some(CommandId::SettingsProfile)
        );
        assert_eq!(
            resolve("/settings/ai/provider"),
            Some(CommandId::SettingsProvider)
        );
        assert_eq!(
            resolve("/settings/ai/model"),
            Some(CommandId::SettingsModel)
        );
        assert_eq!(
            resolve("/settings/ai/context"),
            Some(CommandId::SettingsContext)
        );
        assert_eq!(resolve("/settings/ai/need"), Some(CommandId::SettingsNeed));
        assert_eq!(
            resolve("/settings/ai/prompt"),
            Some(CommandId::SettingsPrompt)
        );
        assert_eq!(resolve("/settings/ui/theme"), Some(CommandId::SettingsTheme));
        assert_eq!(
            resolve("/settings/ui/compact"),
            Some(CommandId::SettingsCompact)
        );
        assert_eq!(
            resolve("/settings/ui/chrome"),
            Some(CommandId::SettingsChrome)
        );
        assert_eq!(
            resolve("/settings/ui/git"),
            Some(CommandId::SettingsGit)
        );
        assert_eq!(
            resolve("/settings/keyboard"),
            Some(CommandId::SettingsKeyboard)
        );
        // Prefixes of registered paths are not
        // commands: strict execution only.
        assert_eq!(resolve("/settings/ai"), None);
        assert_eq!(resolve("/settings/ui"), None);
        assert_eq!(resolve("/settings/ai/need/extra"), None);
    }

    #[test]
    fn malformed_nested_paths_do_not_resolve_or_discover() {
        // Empty segments, trailing slashes and dot
        // segments refuse execution (C3.2).
        for token in [
            "/settings//ai/need",
            "/settings/ai//need",
            "/settings/ai/need/",
            "/settings/",
            "/settings/./ai/need",
            "/settings/ai/../ai/need",
            "//settings/ai/need",
        ] {
            assert_eq!(resolve(token), None, "{token}");
        }
        // And they discover nothing: search sees the
        // text after the one leading slash, so a
        // doubled slash is a malformed query.
        assert!(search("/settings/ai/need").is_empty());
        assert!(search("settings//ai").is_empty());
        assert!(search("//need").is_empty());
    }

    #[test]
    fn trailing_slash_queries_discover_nothing() {
        // E1 corrective: a trailing slash after an
        // intermediate segment used to prefix-match
        // the children in discovery (and Enter then
        // executed the auto-highlighted first child),
        // while strict resolution refused the token.
        // Discovery now mirrors resolution: any empty
        // or dot segment — trailing slash, partial
        // nested path, any case — discovers nothing.
        for query in [
            "settings/",
            "settings/ai/",
            "settings/ui/",
            "ai/",
            "ui/",
            "SETTINGS/",
            "Settings/Ai/",
            "settings/ai/need/",
            "settings/./",
            "ai/../",
        ] {
            assert!(
                search(query).is_empty(),
                "{query} discovered: {:?}",
                paths(search(query))
            );
            assert!(
                search_in(TEST_REGISTRY, query).is_empty(),
                "{query} discovered in the test registry"
            );
        }
        // Valid nested discovery is retained.
        assert_eq!(
            paths(search("settings/ui")),
            vec!["/settings/ui/theme", "/settings/ui/compact", "/settings/ui/chrome", "/settings/ui/git"]
        );
        assert_eq!(paths(search("need")), vec!["/settings/ai/need"]);
        assert_eq!(paths(search("settings/ai/need")), vec!["/settings/ai/need"]);
    }

    #[test]
    fn production_registry_has_no_colliding_names() {
        assert_eq!(registry_problems(REGISTRY), Vec::<String>::new());
        assert_eq!(registry_problems(TEST_REGISTRY), Vec::<String>::new());
    }

    #[test]
    fn registry_problems_names_collisions() {
        static COLLIDING: &[CommandSpec] = &[
            CommandSpec {
                id: CommandId::Model,
                path: "/help",
                aliases: &["/settings"],
                description: "one",
                destructive: false,
            },
            CommandSpec {
                id: CommandId::Settings,
                path: "/settings",
                aliases: &["/HELP"],
                description: "two",
                destructive: false,
            },
        ];
        let problems = registry_problems(COLLIDING);
        assert_eq!(problems.len(), 2, "{problems:?}");
    }

    #[test]
    fn bare_slash_lists_only_top_level_commands() {
        // The bare-slash rule (C3.2 UX revision):
        // `/` alone shows the depth-1 commands in
        // registry order — nested commands surface
        // only under a non-empty query.
        assert_eq!(paths(search_in(TEST_REGISTRY, "")), vec!["/help"]);
        assert_eq!(
            paths(search("")),
            vec!["/model", "/provider", "/clear", "/settings"]
        );
    }

    #[test]
    fn prefix_discovery() {
        // /help prefix-matches (rank 2); the two
        // "choose the …" descriptions substring-match
        // "he" at rank 4, in registry order.
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "he")),
            vec!["/help", "/settings/ai/model", "/settings/ai/provider"]
        );
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "settings/ai/m")),
            vec!["/settings/ai/model"]
        );
        // An alias prefix discovers its command too.
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "back")),
            vec!["/settings/ai/provider"]
        );
    }

    #[test]
    fn nested_path_segment_discovery() {
        // The brief's example: /need discovers the
        // deeply nested command directly.
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "need")),
            vec!["/settings/ai/need"]
        );
        // A trailing multi-segment form also lands
        // at the segment rank.
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "ai/need")),
            vec!["/settings/ai/need"]
        );
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "ai")),
            vec!["/settings/ai/model", "/settings/ai/provider", "/settings/ai/need"]
        );
    }

    #[test]
    fn substring_and_description_discovery() {
        // "odel" is a substring of the path but no
        // segment prefix: rank 4, still found.
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "odel")),
            vec!["/settings/ai/model"]
        );
        // Description-only match.
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "toggle")),
            vec!["/settings/ai/need"]
        );
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "list the")),
            vec!["/help"]
        );
    }

    #[test]
    fn ranking_is_exact_then_prefix_then_segment_then_substring() {
        // Query "h": /help is an exact ALIAS match
        // (rank 1) and leads; the "choose the …"
        // descriptions follow at the substring rank.
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "h")),
            vec!["/help", "/settings/ai/model", "/settings/ai/provider"]
        );
        // Query "ai": all three nested commands hit
        // the segment rank in registry order; /help
        // does not match at all.
        let hits = paths(search_in(TEST_REGISTRY, "ai"));
        assert_eq!(hits.len(), 3);
        // Query "e": every command matches by
        // substring/description; registry order is
        // preserved within the shared rank.
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "e")),
            vec!["/help", "/settings/ai/model", "/settings/ai/provider", "/settings/ai/need"]
        );
        // A prefix match outranks a segment match,
        // which outranks a substring match: with the
        // production registry, "mo" prefix-matches
        // /model (rank 2), segment-matches
        // /settings/ai/model (rank 3), and
        // substring-matches /settings/ui/compact's
        // description ("mode", rank 4) — in that
        // order, regardless of registry position.
        assert_eq!(
            paths(search("mo")),
            vec!["/model", "/settings/ai/model", "/settings/ui/compact"]
        );
        assert_eq!(
            paths(search("m")),
            vec![
                "/model",
                "/settings/ai/model",
                "/settings/ai/prompt",
                "/settings/ui/theme",
                "/settings/ui/compact",
                "/settings/ui/chrome"
            ]
        );
    }

    #[test]
    fn search_is_case_insensitive() {
        assert_eq!(paths(search_in(TEST_REGISTRY, "NEED")), vec!["/settings/ai/need"]);
        assert_eq!(paths(search_in(TEST_REGISTRY, "HeLp")), vec!["/help"]);
        assert_eq!(
            paths(search("MODEL")),
            vec!["/model", "/settings/ai/model"]
        );
    }

    #[test]
    fn no_match_is_empty() {
        assert!(search_in(TEST_REGISTRY, "zzzz").is_empty());
        assert!(search("zzzz").is_empty());
    }

    #[test]
    fn settings_discovery_by_segment_and_prefix() {
        // Nested segment discovery lands on the
        // settings commands directly (C3.2).
        assert_eq!(paths(search("need")), vec!["/settings/ai/need"]);
        assert_eq!(paths(search("ai/need")), vec!["/settings/ai/need"]);
        assert_eq!(paths(search("theme")), vec!["/settings/ui/theme"]);
        assert_eq!(paths(search("keyboard")), vec!["/settings/keyboard"]);
        // A partial canonical-path prefix surfaces
        // the nested children under it (C3.2 UX
        // revision): `/settings/ui` is not itself a
        // command, but typing it discovers theme
        // and compact.
        assert_eq!(
            paths(search("settings/ui")),
            vec!["/settings/ui/theme", "/settings/ui/compact", "/settings/ui/chrome", "/settings/ui/git"]
        );
        // The bare prefix discovers the whole
        // hierarchy: /settings itself at the prefix
        // rank, then its children in registry order.
        let hits = paths(search("settings"));
        assert_eq!(hits.first(), Some(&"/settings"));
        assert_eq!(hits.len(), 12, "{hits:?}");
    }
}

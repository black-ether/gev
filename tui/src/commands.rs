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
    /// List the registered local commands.
    Help,
    /// Open the existing model selector.
    Model,
    /// Open the existing provider selector.
    Provider,
    /// Reset the conversation (the existing
    /// conversation-reset operation).
    Clear,
}

/// One registered command: its canonical path
/// (with leading slash; nested paths allowed, e.g.
/// `/settings/ai/need`), any explicit aliases
/// (also full tokens with leading slash), and the
/// one-line description discovery searches and
/// the suggestion list shows.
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
/// Exactly the commands whose operations exist
/// today — no placeholders for C3.2's settings
/// commands; nested-path support is exercised
/// against test-only registries (see this
/// module's tests) until those land.
pub static REGISTRY: &[CommandSpec] = &[
    CommandSpec {
        id: CommandId::Help,
        path: "/help",
        aliases: &[],
        description: "list the local commands",
        destructive: false,
    },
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
];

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
/// 2. canonical or alias prefix match (the empty
///    query prefix-matches everything, so `/`
///    alone lists the whole registry);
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
pub fn search_in<'a>(specs: &'a [CommandSpec], query: &str) -> Vec<&'a CommandSpec> {
    let q = query.to_lowercase();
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
    /// aliases: production registers neither until
    /// C3.2, but the matching contract must cover
    /// both now.
    static TEST_REGISTRY: &[CommandSpec] = &[
        CommandSpec {
            id: CommandId::Help,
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
        assert_eq!(resolve_in(TEST_REGISTRY, "/help"), Some(CommandId::Help));
        assert_eq!(resolve_in(TEST_REGISTRY, "/h"), Some(CommandId::Help));
        assert_eq!(
            resolve_in(TEST_REGISTRY, "/settings/ai/need"),
            Some(CommandId::Clear)
        );
        assert_eq!(
            resolve_in(TEST_REGISTRY, "/backend"),
            Some(CommandId::Provider)
        );
        // Case-insensitive, but the whole token only.
        assert_eq!(resolve_in(TEST_REGISTRY, "/HELP"), Some(CommandId::Help));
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
    fn production_registry_resolves_its_four_commands() {
        assert_eq!(resolve("/help"), Some(CommandId::Help));
        assert_eq!(resolve("/model"), Some(CommandId::Model));
        assert_eq!(resolve("/provider"), Some(CommandId::Provider));
        assert_eq!(resolve("/clear"), Some(CommandId::Clear));
        assert_eq!(resolve("/mod"), None);
        assert_eq!(resolve("/settings/ai/need"), None);
    }

    #[test]
    fn empty_query_lists_everything_in_registry_order() {
        assert_eq!(
            paths(search_in(TEST_REGISTRY, "")),
            vec!["/help", "/settings/ai/model", "/settings/ai/provider", "/settings/ai/need"]
        );
        assert_eq!(
            paths(search("")),
            vec!["/help", "/model", "/provider", "/clear"]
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
        // A prefix match outranks a substring match
        // on an earlier registry entry: with the
        // production registry, "m" prefix-matches
        // /model (rank 2) and substring-matches
        // /help's description ("commands", rank 4) —
        // /model wins despite /help's earlier
        // registry position.
        assert_eq!(paths(search("mo")), vec!["/model"]);
        assert_eq!(paths(search("m")), vec!["/model", "/help"]);
    }

    #[test]
    fn search_is_case_insensitive() {
        assert_eq!(paths(search_in(TEST_REGISTRY, "NEED")), vec!["/settings/ai/need"]);
        assert_eq!(paths(search_in(TEST_REGISTRY, "HeLp")), vec!["/help"]);
        assert_eq!(paths(search("MODEL")), vec!["/model"]);
    }

    #[test]
    fn no_match_is_empty() {
        assert!(search_in(TEST_REGISTRY, "zzzz").is_empty());
        assert!(search("settings").is_empty());
        assert!(search("need").is_empty(), "no nested settings commands exist yet");
    }
}

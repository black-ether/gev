//! AI explain (Phase 1): the viewer's half of the AI
//! feature — the `ai.toml` path resolution and its
//! default-location wrappers, and the two outline
//! builders that still speak the `rrg` section tree
//! (`section_title`, `outline_context`): the engine
//! consumes the outline as plain text, so the tree
//! walk stays on this side of the boundary. The
//! provider configuration, the API transport,
//! context preparation, retrieval execution and
//! the conversation session's lifecycle — its
//! state, the send/dispatch path and (A5c) the
//! event drain with the NEED loop — live behind
//! the engine boundary
//! (`crate::ai_engine::client`,
//! `crate::ai_engine::context`,
//! `crate::ai_engine::retrieval`,
//! `crate::ai_engine::session`) and are
//! re-exported below, so every historical
//! `crate::ai::…` path keeps resolving.
//!
//! Design rules (see `docs/tui/AI.md` and
//! `~/workspace/rrg-ai-design.md`): AI is a guest in the
//! viewer. The key comes only from the source the
//! provider's auth method names — it is resolved at send
//! time and never stored in a config struct, logged, or
//! placed in a prompt. Requests run on
//! a worker thread and report over a channel; the viewer
//! never blocks on the network. Nothing here can modify a
//! file: Phase 1 is explain-only.


use std::path::PathBuf;

use rrg::model::Section;

use crate::ai_engine::client::{ensure_template_at, load_config_from};
pub use crate::ai_engine::client::{
    append_provider_to_config, blocked_config, build_request_body, config_for,
    endpoint_origin, interpret_auth, list_models, list_models_stored, parse_models,
    parse_need, request_body_bytes, resolve_key, resolve_key_live,
    resolve_key_outcome, resolve_key_with_store, resolve_provider_key,
    resolve_provider_key_live, resolve_provider_key_with_store, spawn_models,
    spawn_models_stored, spawn_request, spawn_request_traced, test_connection,
    try_append_provider_to_config, AiConfig, AiEvent, AiProviders, AppendAttempt,
    AppendFailure, AppendOutcome, AuthMethod, AuthRejection, ChatMessage,
    ChatStep, ConnectionReport, ContextPolicy, CredentialEnvelope, CredentialError,
    CredentialSecret, CredentialStore, EndpointOrigin, KeyResolution, ModelInfo,
    ModelsStep, Need, Provider, SelectionBlock, StoreDeleteOutcome, StoreError,
    StoreWriteOutcome, Usage, AI_TEMPLATE, DEFAULT_BASE_URL, DEFAULT_CREDENTIAL,
    DEFAULT_KEY_ENV, DEFAULT_MODEL,
};

pub use crate::ai_engine::context::{
    context_message, est_messages_tokens, est_tokens, fmt_tokens,
    folded_context_message, merge_ranges, preview_target, protocol_core,
    subtract_visible, system_content, view_context_message, Fetched, Target,
    TargetBlock, PROTOCOL_CONTEXT_FOLDED, PROTOCOL_CONTEXT_VIEW, PROTOCOL_CORE,
};

pub use crate::ai_engine::retrieval::{fetch, HostDocument, SectionEntry};

pub use crate::ai_engine::session::{
    AnswerDisposition, CancelReport, Outcome, Refusal, SendOutcome, Session,
    MAX_FETCH_ROUNDS, SOFT_CAP_TOKENS,
};

/// The `ai.toml` path: `<home>/.config/gev/ai.toml`,
/// beside the theme and state files.
pub fn ai_path() -> Option<PathBuf> {
    crate::theme::config_file_path("ai.toml")
}


/// Load the provider set from `ai.toml`'s default
/// location: the viewer resolves the path (see
/// `ai_path`) and the engine loads from it (see
/// `AiProviders::load_from`). A missing or unreadable
/// file yields the defaults.
pub fn load_providers() -> AiProviders {
    match ai_path() {
        Some(path) => AiProviders::load_from(&path),
        None => AiProviders::default(),
    }
}

/// Load the config from its default location. A missing
/// or unreadable file yields the defaults.
pub fn load_config() -> AiConfig {
    match ai_path() {
        Some(path) => load_config_from(&path),
        None => AiConfig::default(),
    }
}

/// Create the template `ai.toml` when none exists
/// (best-effort, never overwrites — the theme template's
/// discipline). Returns the path when one is known.
pub fn ensure_template() -> Option<PathBuf> {
    let path = ai_path()?;
    ensure_template_at(&path);
    Some(path)
}

/// Append a provider to the `ai.toml` at its default
/// location, with the detailed outcome (see
/// `try_append_provider_to_config`): the gate's
/// ineligibility verdict, the already-committed
/// resolution, and typed persistence failures are
/// distinct answers. When no config path resolves
/// there is no file to append to — the ineligible
/// verdict, and the caller's state fallback is the
/// only home (as it was when this returned
/// `AppendOutcome::FellBack` for the same case).
pub fn append_provider(provider: &Provider) -> AppendAttempt {
    match ai_path() {
        Some(path) => try_append_provider_to_config(&path, provider),
        None => AppendAttempt::Ineligible,
    }
}

/// A section's display title: its description, falling
/// back to its kind when the description is empty.
pub fn section_title(section: &Section) -> String {
    let d = section.description.trim();
    if d.is_empty() {
        section.kind.trim().to_string()
    } else {
        d.to_string()
    }
}

/// The folded outline as context text: one line per
/// section, indented two spaces per depth, carrying its
/// line range and title. The section at `target_path`
/// (an index path into `sections`) gets the `>>>`
/// prefix the protocol core describes.
pub fn outline_context(sections: &[Section], target_path: Option<&[usize]>) -> String {
    fn walk(
        out: &mut String,
        sections: &[Section],
        depth: usize,
        path: &mut Vec<usize>,
        target: Option<&[usize]>,
    ) {
        for (i, s) in sections.iter().enumerate() {
            path.push(i);
            let marked = target == Some(path.as_slice());
            out.push_str(if marked { ">>> " } else { "    " });
            for _ in 0..depth {
                out.push_str("  ");
            }
            out.push_str(&format!(
                "{}-{}  {}\n",
                s.start_line,
                s.end_line,
                section_title(s)
            ));
            walk(out, &s.children, depth + 1, path, target);
            path.pop();
        }
    }
    let mut out = String::new();
    walk(&mut out, sections, 0, &mut Vec::new(), target_path);
    out
}


#[cfg(test)]
mod tests {
    use super::*;

    fn section(kind: &str, desc: &str, a: usize, b: usize, children: Vec<Section>) -> Section {
        Section {
            kind: kind.to_string(),
            description: desc.to_string(),
            start_line: a,
            end_line: b,
            start_byte: None,
            end_byte: None,
            comment: None,
            comment_origin: rrg::model::CommentOrigin::Leading,
            comment_lines: None,
            children,
            members: Vec::new(),
            synthetic: false,
            gap: false,
            skipped: Vec::new(),
            hidden_descendants: 0,
        }
    }

    #[test]
    fn outline_context_marks_the_target_line() {
        let tree = vec![section(
            "impl",
            "impl App",
            10,
            90,
            vec![section("fn", "fn handle_key", 20, 40, vec![])],
        )];
        let out = outline_context(&tree, Some(&[0, 0]));
        assert!(out.contains("    10-90  impl App\n"), "got:\n{out}");
        assert!(out.contains(">>>   20-40  fn handle_key\n"), "got:\n{out}");
        let out = outline_context(&tree, None);
        assert!(!out.contains(">>>"), "got:\n{out}");
    }
}

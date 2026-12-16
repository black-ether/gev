//! The AI engine's provider-configuration and
//! API-transport core: the `ai.toml` provider set
//! (parsing, resolution, the template, provider
//! appends), the API-key lookup, and the streaming
//! chat-completions client (OpenRouter first),
//! including the traced request path the research
//! logger (`super::ailog`) records.
//!
//! Design rules (see `docs/tui/AI.md` and
//! `~/workspace/rrg-ai-design.md`): AI is a guest in
//! the viewer. The key comes only from the source
//! the provider's auth method names (the environment
//! variable, or — once the gevcard store lands —
//! the credential store) — it is resolved at send
//! time and never stored in a config struct, logged,
//! or placed in a prompt. Requests run on a worker thread and report
//! over a channel; the caller never blocks on the
//! network. Nothing here modifies a source file:
//! the only writes are the config template and the
//! provider appends the user explicitly requests.
//!
//! This module sits behind the `ai_engine` boundary
//! and resolves no paths of its own: the host
//! resolves the `ai.toml` location (the viewer's
//! home chain) and hands the path in, so the editor
//! and any future standalone interface share the one
//! config file and this one loader.

mod config;
mod provider_write;
mod models;
mod credentials;
mod protocol;
mod transport;

#[cfg(test)]
mod tests;

// Re-exports keep every existing `client::X` path valid.
pub use self::config::*;
pub use self::provider_write::*;
pub use self::models::*;
pub use self::credentials::*;
pub use self::protocol::*;
pub use self::transport::*;

//! The shared AI engine boundary: the parts of gev's AI
//! functionality that must stay independent of the viewer
//! — no dependencies on the viewer's `Model`, Ratatui,
//! Crossterm, the `rrg` library, Tree-sitter or Syntect.
//!
//! Extraction is incremental (A0 audit sequence): modules
//! join this boundary one reviewed step at a time. A1
//! brings only the research logger, the dependency
//! graph's one true leaf (std + serde_json, data-in API).
//! A2 adds the provider-configuration and API-transport
//! core (`client`): it resolves no paths of its own —
//! the host hands in the `ai.toml` location — so its
//! surface stays std + serde + serde_json + toml + ureq,
//! plus the logger beside it. A3 adds context
//! preparation (`context`): the three policies'
//! builders over plain data — the host hands in the
//! outline or view text and the target, and the
//! builders never see the host's document model.
//! A4 adds retrieval execution (`retrieval`): the
//! NEED fetch resolves against the host's current
//! document through a narrow plain-data interface
//! (`HostDocument`) — the host supplies its live
//! lines, a flat section snapshot and find; the
//! traversal and document knowledge stay with the
//! host, the resolution lives here.
//! A5b adds the conversation session (`session`):
//! the engine-owned lifecycle state — the resolved
//! config snapshot, the history, the in-flight
//! request, the NEED loop counters, the soft-cap
//! gate and the logging state group — plus the
//! send/dispatch path. The host hands in its
//! resolved config and its host-created logger, and
//! assembles each send's messages. A5c moves the
//! event drain in with it: `Session::poll` owns the
//! stream accumulation, the finish logic and the
//! NEED fetch/cap machinery, and returns ordered
//! presentation outcomes the host applies verbatim;
//! only cancellation still lives host-side, reaching
//! the state through the session's marked A5d
//! transitional accessors.

pub mod ailog;
pub mod client;
pub mod context;
pub mod retrieval;
pub mod session;

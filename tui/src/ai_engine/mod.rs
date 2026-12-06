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
//! plus the logger beside it.

pub mod ailog;
pub mod client;

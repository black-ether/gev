//! The shared AI engine boundary: the parts of gev's AI
//! functionality that must stay independent of the viewer
//! — no dependencies on the viewer's `Model`, Ratatui,
//! Crossterm, the `rrg` library, Tree-sitter or Syntect.
//!
//! Extraction is incremental (A0 audit sequence): modules
//! join this boundary one reviewed step at a time. A1
//! brings only the research logger, the dependency
//! graph's one true leaf (std + serde_json, data-in API).

pub mod ailog;

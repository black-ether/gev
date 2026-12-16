//! `gev` — an inline, clickable outline viewer for `rrg`
//! (TUI Step 0 prototype; see `docs/archive/early-development/STEP-0-PLAN.md`).
//!
//! The viewer is a standalone crate that depends on the `rrg`
//! library by path. It reuses the library's section production
//! (tiers + detection) and mirrors its text renderer's line
//! formats so the collapsed view is byte-identical to the CLI's
//! output. It modifies no `rrg` code.

pub mod ai;
// The research logger lives behind the `gev_ai`
// boundary (A1); this re-export preserves the
// historical `crate::ailog` path so no call site
// changes. (The A7c `crate::ai_engine` re-export
// shim is gone at A7d: call sites name `gev_ai`
// directly.)
pub use gev_ai::ailog;
pub mod app;
pub mod clipboard;
pub mod commands;
pub mod comments;
pub mod edit;
pub mod fallback;
pub mod find;
pub mod help;
pub mod highlight;
pub mod keybindings;
pub mod model;
pub mod outline;
pub mod rawfile;
pub mod repo;
pub mod state;
pub mod textsel;
pub mod theme;

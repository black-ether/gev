//! `gev` — an inline, clickable outline viewer for `rrg`
//! (TUI Step 0 prototype; see `docs/tui/STEP-0-PLAN.md`).
//!
//! The viewer is a standalone crate that depends on the `rrg`
//! library by path. It reuses the library's section production
//! (tiers + detection) and mirrors its text renderer's line
//! formats so the collapsed view is byte-identical to the CLI's
//! output. It modifies no `rrg` code.

pub mod ai;
pub mod ailog;
pub mod app;
pub mod clipboard;
pub mod comments;
pub mod edit;
pub mod fallback;
pub mod find;
pub mod help;
pub mod highlight;
pub mod model;
pub mod outline;
pub mod rawfile;
pub mod state;
pub mod textsel;
pub mod theme;

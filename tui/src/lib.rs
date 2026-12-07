//! `gev` — an inline, clickable outline viewer for `rrg`
//! (TUI Step 0 prototype; see `docs/tui/STEP-0-PLAN.md`).
//!
//! The viewer is a standalone crate that depends on the `rrg`
//! library by path. It reuses the library's section production
//! (tiers + detection) and mirrors its text renderer's line
//! formats so the collapsed view is byte-identical to the CLI's
//! output. It modifies no `rrg` code.

pub mod ai;
// A7c re-export shim: the AI engine now lives in the
// standalone `gev-ai` package (../ai); this re-export
// preserves the historical `crate::ai_engine` path so
// no call site changes at this checkpoint. The shim
// is temporary — call sites migrate off it and it is
// removed in A7d.
pub use gev_ai as ai_engine;
pub mod aistate;
// The research logger lives behind the `ai_engine`
// boundary (A1); this re-export preserves the historical
// `crate::ailog` path so no call site changes.
pub use ai_engine::ailog;
pub mod app;
pub mod clipboard;
pub mod comments;
pub mod edit;
pub mod fallback;
pub mod find;
pub mod help;
pub mod highlight;
pub mod manage;
pub mod model;
pub mod outline;
pub mod rawfile;
pub mod state;
pub(crate) mod statefile;
pub mod textsel;
pub mod theme;

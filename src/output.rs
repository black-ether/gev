//! Text and JSON rendering of outlines and `get` output.
//!
//! Text outline format (spec):
//! ```text
//! src/parser.rs  rust  412L  tier=treesitter  @9f3a1c
//! [1] imports  L1-12
//! [2] struct Parser  L14-30   // Recursive-descent parser state.
//! ```
//! Two-space indent per nesting level; `(+N)` marks hidden descendants
//! when folded. `get` prints `  42 | code` lines (`--raw` removes prefixes).
//!
//! P0: stub. P1 implements rendering (and the depth folding / `(+N)`
//! accounting that depends on the complete pre-order ids in `model`).

use crate::model::FileOutline;

/// Render one file's outline as text at the given depth.
pub fn render_outline_text(_outline: &FileOutline, _depth: usize) -> String {
    // TODO(P1)
    String::new()
}

/// Render one file's outline as JSON.
pub fn render_outline_json(_outline: &FileOutline) -> String {
    // TODO(P1)
    String::new()
}

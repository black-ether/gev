//! `rrg` — fast, language-agnostic code outline CLI.
//!
//! Prints a folded, numbered outline of source files: structure, comments,
//! line ranges. A second command (`rrg get`) fetches a section by number.
//! Consumer is a small language model (0.3B–2B) that cannot read whole files.

pub mod cli;
pub mod detect;
pub mod extract;
pub mod lines;
pub mod model;
pub mod output;
pub mod rules;
pub mod tier1;
pub mod tier2;
pub mod tier3;
#[cfg(test)]
mod test_temp;
pub mod timing;
pub mod tree;

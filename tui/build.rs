//! Build-time grammar compilation for the syntect fallback
//! highlighter (`src/fallback.rs`): parse the vendored
//! `.sublime-syntax` files in `syntaxes/` (see
//! `syntaxes/PROVENANCE.md`) into a syntect `SyntaxSet` and
//! serialize it as a binary dump next to the build outputs.
//! The runtime loads the dump (`OUT_DIR/fallback-syntaxes.bin`,
//! ~10 ms) instead of parsing YAML at every startup (~0.5 s).
//!
//! A grammar that fails to parse or link fails the BUILD,
//! loudly — the fallback must never ship a silently broken
//! syntax set.

use std::env;
use std::path::PathBuf;

use syntect::dumps::dump_binary;
use syntect::parsing::SyntaxSetBuilder;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let syntax_dir = manifest.join("syntaxes");
    println!("cargo:rerun-if-changed={}", syntax_dir.display());

    let mut builder = SyntaxSetBuilder::new();
    builder
        .add_from_folder(&syntax_dir, true)
        .expect("vendored .sublime-syntax files must parse");
    let set = builder.build();

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("fallback-syntaxes.bin");
    std::fs::write(&out, dump_binary(&set)).expect("write fallback syntax dump");
}

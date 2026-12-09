//! A7a — characterisation pins for the crate
//! extraction (plan §8, checkpoint A7a), with the
//! assembly pins converted at A7e (see below).
//! The file's baselines:
//!
//! 1. **The shared provider-resolution assembly
//!    behaves as established.** At A7a this file
//!    pinned that the hand-written assembly copies
//!    (panel shape, manage shape, host shape)
//!    AGREE with each other. A7e retired the
//!    copies for the one snapshot-in assembly
//!    (`AiProviders::merged_with_state` /
//!    `resolve_for_use`), and Jojo's A7e
//!    requirement converted these pins from
//!    equivalence characterisations into direct
//!    regression tests: each test now states its
//!    input and asserts the expected resolved
//!    outcome itself — provider, endpoint, model,
//!    block stand-in — never merely that two
//!    implementations agree. The conversions:
//!    `a7a_assembly_copies_agree_on_plain_and_fallback_selections`
//!    → `a7e_snapshot_assembly_resolves_the_selector_and_a_fallback_pick`;
//!    `a7a_assembly_copies_agree_on_a_blocked_selection`
//!    → `a7e_snapshot_assembly_blocks_a_removed_selection`;
//!    `a7a_assembly_model_override_is_the_only_input_difference`
//!    → `a7e_resolve_for_use_applies_the_remembered_override`.
//! 2. **The engine boundary holds textually.** The
//!    initial form of the plan §6 source-level
//!    check: the `ai_engine` tree and `manage.rs`
//!    name no editor or rendering crate. (The
//!    closure-level check lands with the crate
//!    itself, per the corrected R3 form recorded
//!    in docs/archive/checkpoints/A7A-RECOVERY.md.)

use gev::ai::{AiProviders, AuthMethod};
use gev_ai::aistate::{AddedProvider, AiSlice, BlockedSelection};
use std::path::PathBuf;

fn test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "gev-a7a-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const AI_TOML: &str = "provider = \"Alpha\"\n\n[[providers]]\nname = \"Alpha\"\nbase_url = \"https://alpha.test/v1\"\napi_key_env = \"ALPHA_KEY\"\nmodel = \"alpha/m1\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"https://beta.test/v1\"\napi_key_env = \"BETA_KEY\"\nmodel = \"beta/m1\"\n";

fn fixture(tag: &str) -> (PathBuf, PathBuf) {
    let dir = test_dir(tag);
    let ai = dir.join("ai.toml");
    std::fs::write(&ai, AI_TOML).unwrap();
    (dir, ai)
}

fn gamma_fallback() -> AddedProvider {
    AddedProvider {
        name: "Gamma".to_string(),
        base_url: "https://gamma.test/v1".to_string(),
        model: "gamma/m1".to_string(),
        api_key_env: String::new(),
        auth: AuthMethod::Stored,
        credential: "gamma-main".to_string(),
        unknown: Vec::new(),
    }
}

#[test]
fn a7e_snapshot_assembly_resolves_the_selector_and_a_fallback_pick() {
    // Converted from A7a's
    // `a7a_assembly_copies_agree_on_plain_and_fallback_selections`:
    // the same inputs, asserted directly against
    // the established expected outcomes through the
    // one shared assembly.
    //
    // No pick: the config selector (Alpha) is the
    // resolution, with Alpha's own endpoint, model
    // and key source, and no block.
    let slice = AiSlice::default();
    let (dir, ai) = fixture("selector");
    let parsed = AiProviders::load_from(&ai);
    let cfg = parsed.resolve_for_use(&slice);
    assert_eq!(cfg.provider_name, "Alpha");
    assert_eq!(cfg.base_url, "https://alpha.test/v1");
    assert_eq!(cfg.model, "alpha/m1");
    assert_eq!(cfg.api_key_env, "ALPHA_KEY");
    assert!(cfg.selection_block.is_none());
    std::fs::remove_dir_all(&dir).ok();

    // Pick the state-fallback provider: the merged
    // set — not the file alone — is what resolves.
    // The builder's list is the file's entries in
    // order with the fallback appended, and the
    // resolution carries the fallback's own
    // endpoint, auth method and credential
    // reference.
    let slice = AiSlice {
        provider: Some("Gamma".to_string()),
        providers: vec![gamma_fallback()],
        ..AiSlice::default()
    };
    let (dir, ai) = fixture("fallback");
    let parsed = AiProviders::load_from(&ai);
    let merged = parsed.merged_with_state(&slice);
    let names: Vec<&str> = merged.list.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Alpha", "Beta", "Gamma"]);
    let cfg = parsed.resolve_for_use(&slice);
    assert_eq!(cfg.provider_name, "Gamma");
    assert_eq!(cfg.base_url, "https://gamma.test/v1");
    assert_eq!(cfg.model, "gamma/m1");
    assert_eq!(cfg.auth, AuthMethod::Stored);
    assert_eq!(cfg.credential, "gamma-main");
    assert!(cfg.selection_block.is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a7e_snapshot_assembly_blocks_a_removed_selection() {
    // Converted from A7a's
    // `a7a_assembly_copies_agree_on_a_blocked_selection`:
    // the security-sensitive input, asserted
    // directly. The pick names a provider a removal
    // blocked. A fallback twin stands under the
    // name in the slice, but the file's own Beta
    // wins the merge — and NEITHER definition is
    // what resolution returns: the blocked stand-in
    // is, with the block's name and reason and no
    // endpoint, model or key source.
    let slice = AiSlice {
        provider: Some("Beta".to_string()),
        providers: vec![AddedProvider {
            name: "Beta".to_string(),
            base_url: "https://twin.test/v1".to_string(),
            model: "twin/m1".to_string(),
            api_key_env: "TWIN_KEY".to_string(),
            auth: AuthMethod::Env,
            credential: String::new(),
            unknown: Vec::new(),
        }],
        blocked: vec![BlockedSelection {
            name: "Beta".to_string(),
            reason: "removed; a twin stands in".to_string(),
        }],
        ..AiSlice::default()
    };
    let (dir, ai) = fixture("blocked");
    let parsed = AiProviders::load_from(&ai);
    let merged = parsed.merged_with_state(&slice);
    // The set itself is honest about what stands
    // under the name: the file's Beta (the merge's
    // file-wins rule), NOT the twin — the block,
    // not absence or substitution, is what makes
    // the name un-sendable.
    let standing = merged
        .provider_named("Beta")
        .expect("Beta stands in the merged set");
    assert_eq!(standing.base_url, "https://beta.test/v1");
    assert_eq!(merged.selection_blocks.len(), 1);
    assert_eq!(merged.selection_blocks[0].provider_name, "Beta");
    let cfg = parsed.resolve_for_use(&slice);
    assert_eq!(cfg.provider_name, "Beta");
    let block = cfg
        .selection_block
        .clone()
        .expect("the block is carried");
    assert_eq!(block.provider_name, "Beta");
    assert_eq!(block.reason, "removed; a twin stands in");
    assert!(
        cfg.base_url.is_empty() && cfg.model.is_empty() && cfg.api_key_env.is_empty(),
        "the blocked stand-in carries nothing sendable: {cfg:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a7e_resolve_for_use_applies_the_remembered_override() {
    // Converted from A7a's
    // `a7a_assembly_model_override_is_the_only_input_difference`:
    // the override seam, asserted as two expected
    // outcomes rather than a difference between
    // shapes. resolve-for-use applies the
    // snapshot's remembered override for the pick;
    // the builder + `resolve(pick, None)` — the
    // panel's deliberate shape, which applies its
    // override at its own second step — yields the
    // definition's model. Everything else about
    // the two configs is the established Alpha
    // resolution.
    let mut slice = AiSlice {
        provider: Some("Alpha".to_string()),
        ..AiSlice::default()
    };
    slice.set_model("Alpha", "alpha/override");
    let (dir, ai) = fixture("override");
    let parsed = AiProviders::load_from(&ai);
    let for_use = parsed.resolve_for_use(&slice);
    assert_eq!(for_use.provider_name, "Alpha");
    assert_eq!(for_use.model, "alpha/override", "the remembered override");
    assert_eq!(for_use.base_url, "https://alpha.test/v1");
    let panel_shape = parsed
        .merged_with_state(&slice)
        .resolve(slice.provider.as_deref(), None);
    assert_eq!(panel_shape.provider_name, "Alpha");
    assert_eq!(panel_shape.model, "alpha/m1", "the definition's model");
    let mut for_use_rest = for_use.clone();
    for_use_rest.model = panel_shape.model.clone();
    assert_eq!(for_use_rest, panel_shape, "identical apart from the model field");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a7a_engine_sources_name_no_editor_or_rendering_crate() {
    // Plan §6 check 3, initial form: the textual
    // boundary the A6h proof established by imports,
    // kept green as a test until the crate manifest
    // makes it compiler-enforced (A7c) and the CI
    // closure assertion joins it (R3 form, A7d).
    // A7c: the engine tree now lives in the gev-ai
    // package (../../ai/src); the walk follows it —
    // the manifest is the primary enforcement now,
    // this test keeps the textual form green over
    // the moved sources. A7d: the management layer
    // and the AI state owner joined the same tree,
    // so the walk covers them too — nothing of the
    // moving set remains in gev's sources.
    // Scope: the engine tree and the management
    // layer — the two components A7 moves. The
    // state module was deliberately NOT in scope
    // at A7a: it still named the theme module
    // (the preset seam). A7b removed that seam;
    // the state layer's own boundary is pinned
    // separately by
    // `a7b_state_layer_names_no_theme_item` below.
    let mut files = Vec::new();
    let engine = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ai/src");
    let mut stack = vec![engine];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    assert!(files.len() > 10, "the walk found the engine tree: {}", files.len());
    const FORBIDDEN: [&str; 8] = [
        "ratatui",
        "crossterm",
        "syntect",
        "tree_sitter",
        "tree-sitter",
        "crate::app",
        "crate::theme",
        "rrg::",
    ];
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        for token in FORBIDDEN {
            assert!(
                !text.contains(token),
                "{} names the forbidden token {token:?}",
                file.display()
            );
        }
    }
}

#[test]
fn a7b_state_layer_names_no_theme_item() {
    // A7b's boundary, in the same textual form as
    // the A7a check above: the state layer — the
    // viewer owner (`state.rs`), the AI owner
    // (`aistate.rs`) and the shared file machinery
    // (`statefile.rs`) — names no theme item. The
    // preset crosses the layer as a plain string
    // and the file path resolves through the
    // engine's paths module, so the dependency the
    // A6h audit flagged as A7's one decision item
    // is gone from the sources, not merely unused.
    // A7d: the layer now spans two crates — the
    // viewer owner (`state.rs`) stays in gev; the
    // AI owner (`aistate.rs`) and the shared file
    // machinery (`statefile.rs`) live in gev-ai.
    // The check follows the layer, not the crate.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let ai_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ai/src");
    const FORBIDDEN: [&str; 3] = ["PresetId", "crate::theme", "theme::"];
    for (dir, name) in [
        (&root, "state.rs"),
        (&ai_root, "aistate.rs"),
        (&ai_root, "statefile.rs"),
    ] {
        let file = dir.join(name);
        let text = std::fs::read_to_string(&file).unwrap();
        for token in FORBIDDEN {
            assert!(
                !text.contains(token),
                "{} names the forbidden token {token:?}",
                file.display()
            );
        }
    }
}

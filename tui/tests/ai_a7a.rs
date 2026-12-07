//! A7a — characterisation pins for the crate
//! extraction (plan §8, checkpoint A7a). Nothing
//! here moves or changes production behaviour; the
//! file pins three baselines A7b–A7e rely on:
//!
//! 1. **The provider-resolution assembly copies
//!    agree.** The load → merge → thread-blocks →
//!    resolve assembly is written out in several
//!    hosts today (the panel's `ai_reresolve`,
//!    manage's test-only `send_path_cfg`, the panel
//!    tests' engine twin, the A6h host proof). The
//!    copies reachable through the public surface
//!    are re-assembled here side by side — panel
//!    shape, manage shape, host shape — and pinned
//!    to produce the same resolved `AiConfig` for
//!    the same inputs, including a blocked
//!    selection. The panel's own copy lives behind
//!    `Model` and is exercised by its in-crate
//!    equivalence tests (the A6a group-2 pins); the
//!    gap is recorded in A7A-RECOVERY.md, not
//!    papered over here.
//! 2. **The model-override input difference is
//!    the only difference.** The host shape passes
//!    the remembered per-provider override into
//!    `resolve`; the panel/manage shapes pass
//!    `None` at this step (the panel applies its
//!    override through its own second resolve).
//!    Pinned field-by-field so A7e's shared
//!    operation starts from a characterised seam.
//! 3. **The engine boundary holds textually.** The
//!    initial form of the plan §6 source-level
//!    check: the `ai_engine` tree and `manage.rs`
//!    name no editor or rendering crate. (The
//!    closure-level check lands with the crate
//!    itself, per the corrected R3 form recorded
//!    in A7A-RECOVERY.md.)

use gev::ai::{AiConfig, AiProviders, AuthMethod, Provider, SelectionBlock};
use gev_ai::aistate::{self, AddedProvider, AiSlice, BlockedSelection};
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

fn provider_from_added(added: &AddedProvider) -> Provider {
    Provider {
        name: added.name.clone(),
        base_url: added.base_url.clone(),
        model: added.model.clone(),
        api_key_env: added.api_key_env.clone(),
        auth: added.auth,
        credential: added.credential.clone(),
    }
}

/// The panel shape (`ai_reresolve`): fallbacks and
/// blocks mapped from the in-memory state slice the
/// caller holds; resolve with the pick and NO
/// override at this step.
fn assemble_panel_shape(ai: &std::path::Path, slice: &AiSlice) -> AiConfig {
    let parsed = AiProviders::load_from(ai);
    let fallbacks: Vec<Provider> = slice.providers.iter().map(provider_from_added).collect();
    let mut merged = parsed.merged_with_fallbacks(&fallbacks);
    merged.selection_blocks = slice
        .blocked
        .iter()
        .map(|b| SelectionBlock {
            provider_name: b.name.clone(),
            reason: b.reason.clone(),
        })
        .collect();
    merged.resolve(slice.provider.as_deref(), None)
}

/// The manage shape (`send_path_cfg`): the state
/// slice is re-read from the state file inside the
/// assembly; an explicit pick is the argument.
fn assemble_manage_shape(
    ai: &std::path::Path,
    state_path: &std::path::Path,
    pick: Option<&str>,
) -> AiConfig {
    let slice = aistate::load_from_path(state_path);
    let parsed = AiProviders::load_from(ai);
    let fallbacks: Vec<Provider> = slice.providers.iter().map(provider_from_added).collect();
    let mut merged = parsed.merged_with_fallbacks(&fallbacks);
    merged.selection_blocks = slice
        .blocked
        .iter()
        .map(|b| SelectionBlock {
            provider_name: b.name.clone(),
            reason: b.reason.clone(),
        })
        .collect();
    merged.resolve(pick, None)
}

/// The host shape (A6h proof): like the panel
/// shape, but the remembered per-provider model
/// override for the pick is passed into resolve.
fn assemble_host_shape(ai: &std::path::Path, slice: &AiSlice) -> AiConfig {
    let merged = {
        let parsed = AiProviders::load_from(ai);
        let fallbacks: Vec<Provider> = slice.providers.iter().map(provider_from_added).collect();
        let mut merged = parsed.merged_with_fallbacks(&fallbacks);
        merged.selection_blocks = slice
            .blocked
            .iter()
            .map(|b| SelectionBlock {
                provider_name: b.name.clone(),
                reason: b.reason.clone(),
            })
            .collect();
        merged
    };
    merged.resolve(
        slice.provider.as_deref(),
        slice
            .provider
            .as_deref()
            .and_then(|p| slice.model_for(p)),
    )
}

const AI_TOML: &str = "provider = \"Alpha\"\n\n[[providers]]\nname = \"Alpha\"\nbase_url = \"https://alpha.test/v1\"\napi_key_env = \"ALPHA_KEY\"\nmodel = \"alpha/m1\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"https://beta.test/v1\"\napi_key_env = \"BETA_KEY\"\nmodel = \"beta/m1\"\n";

fn fixture(tag: &str, slice: &AiSlice) -> (PathBuf, PathBuf, PathBuf) {
    let dir = test_dir(tag);
    let ai = dir.join("ai.toml");
    std::fs::write(&ai, AI_TOML).unwrap();
    let state_path = dir.join("state.toml");
    // Persist the slice through the state layer's
    // own surface, so the manage shape reads exactly
    // what a host's writes leave behind.
    let mut ops = Vec::new();
    if let Some(p) = &slice.provider {
        ops.push(aistate::AiStateOp::SetAiProvider(Some(p.clone())));
    }
    for (provider, model) in &slice.models {
        ops.push(aistate::AiStateOp::SetAiModel {
            provider: provider.clone(),
            model: model.clone(),
        });
    }
    if !slice.providers.is_empty() {
        ops.push(aistate::AiStateOp::SetAiProviders(slice.providers.clone()));
    }
    if !slice.blocked.is_empty() {
        ops.push(aistate::AiStateOp::SetAiBlocked(slice.blocked.clone()));
    }
    if !ops.is_empty() {
        aistate::transact_state(&state_path, &gev_ai::persist::TransactOpts::default(), &ops)
            .unwrap();
    }
    (dir, ai, state_path)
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
fn a7a_assembly_copies_agree_on_plain_and_fallback_selections() {
    // No pick: the config selector (Alpha) resolves
    // identically through all three shapes.
    let slice = AiSlice::default();
    let (dir, ai, state_path) = fixture("agree-selector", &slice);
    let panel = assemble_panel_shape(&ai, &slice);
    let manage = assemble_manage_shape(&ai, &state_path, slice.provider.as_deref());
    let host = assemble_host_shape(&ai, &slice);
    assert_eq!(panel, manage);
    assert_eq!(panel, host);
    assert_eq!(panel.provider_name, "Alpha");
    assert!(panel.selection_block.is_none());
    std::fs::remove_dir_all(&dir).ok();

    // Pick the state-fallback provider: the merged
    // set — not the file alone — is what resolves,
    // identically in every shape.
    let slice = AiSlice {
        provider: Some("Gamma".to_string()),
        providers: vec![gamma_fallback()],
        ..AiSlice::default()
    };
    let (dir, ai, state_path) = fixture("agree-fallback", &slice);
    let panel = assemble_panel_shape(&ai, &slice);
    let manage = assemble_manage_shape(&ai, &state_path, slice.provider.as_deref());
    let host = assemble_host_shape(&ai, &slice);
    assert_eq!(panel, manage);
    assert_eq!(panel, host);
    assert_eq!(panel.provider_name, "Gamma");
    assert_eq!(panel.base_url, "https://gamma.test/v1");
    assert_eq!(panel.auth, AuthMethod::Stored);
    assert_eq!(panel.credential, "gamma-main");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a7a_assembly_copies_agree_on_a_blocked_selection() {
    // The security-sensitive input: the pick names
    // a provider a removal blocked (a promoted twin
    // stands under the name in the fallback list).
    // Every assembly shape must produce the blocked
    // stand-in — same name, same reason, no endpoint
    // — never the twin's definition.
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
    let (dir, ai, state_path) = fixture("agree-blocked", &slice);
    let panel = assemble_panel_shape(&ai, &slice);
    let manage = assemble_manage_shape(&ai, &state_path, slice.provider.as_deref());
    let host = assemble_host_shape(&ai, &slice);
    assert_eq!(panel, manage);
    assert_eq!(panel, host);
    assert_eq!(panel.provider_name, "Beta");
    let block = panel
        .selection_block
        .clone()
        .expect("the block is carried");
    assert_eq!(block.provider_name, "Beta");
    assert_eq!(block.reason, "removed; a twin stands in");
    assert!(
        panel.base_url.is_empty(),
        "the blocked stand-in carries no endpoint: {panel:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a7a_assembly_model_override_is_the_only_input_difference() {
    // With a remembered override for the pick, the
    // panel and manage shapes (override: None at
    // this step) agree with each other, and the host
    // shape (override passed in) agrees with them in
    // every field EXCEPT the model, which is exactly
    // the override. A7e's shared operation takes the
    // complete snapshot; this pin characterises the
    // seam it replaces.
    let mut slice = AiSlice {
        provider: Some("Alpha".to_string()),
        ..AiSlice::default()
    };
    slice.set_model("Alpha", "alpha/override");
    let (dir, ai, state_path) = fixture("agree-override", &slice);
    let panel = assemble_panel_shape(&ai, &slice);
    let manage = assemble_manage_shape(&ai, &state_path, slice.provider.as_deref());
    let host = assemble_host_shape(&ai, &slice);
    assert_eq!(panel, manage);
    assert_eq!(panel.model, "alpha/m1", "the definition's model");
    assert_eq!(host.model, "alpha/override", "the remembered override");
    let mut host_rest = host.clone();
    host_rest.model = panel.model.clone();
    assert_eq!(host_rest, panel, "identical apart from the model field");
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

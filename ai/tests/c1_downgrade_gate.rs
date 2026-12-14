//! C1 downgrade round-trip gate (D2), written against the
//! PRE-C1 public API only: it must compile and pass on the
//! pre-C1 tree. It proves that a `state.toml` carrying the
//! C1 assignment keys (`profile_cli`, `profile_editor`) —
//! unknown scalars to the pre-C1 AI owner — survives a
//! pre-C1 AI-owner write (the downgrade scenario: the user
//! assigns profiles under C1, then runs a pre-C1 binary,
//! whose writes must not silently drop the assignments).

use gev_ai::aistate::{transact_state, AiStateOp};
use gev_ai::persist::TransactOpts;

#[test]
fn prec1_ai_owner_write_preserves_c1_assignment_keys() {
    let dir = std::env::temp_dir().join(format!(
        "gev-c1-downgrade-gate-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("state.toml");
    // A state file as the C1 build would leave it: the
    // legacy AI keys, the viewer keys, and the two new
    // assignment scalars.
    std::fs::write(
        &path,
        "preset = \"Matrix\"\ncompact = true\ncomments = false\nai_provider = \"Ollama\"\nprofile_cli = \"research\"\nprofile_editor = \"default\"\n\n[ai_models]\n\"Ollama\" = \"qwen3.5:0.8b\"\n",
    )
    .unwrap();

    // A pre-C1 AI-owner write: change the remembered pick.
    let commit = transact_state(
        &path,
        &TransactOpts::default(),
        &[AiStateOp::SetAiProvider(Some("OpenRouter".to_string()))],
    )
    .expect("pre-C1 transact must succeed");
    assert_eq!(commit.state.provider.as_deref(), Some("OpenRouter"));

    let after = std::fs::read_to_string(&path).unwrap();
    assert!(
        after.contains("profile_cli = \"research\""),
        "the C1 assignment key profile_cli must survive a pre-C1 AI-owner write; got:\n{after}"
    );
    assert!(
        after.contains("profile_editor = \"default\""),
        "the C1 assignment key profile_editor must survive a pre-C1 AI-owner write; got:\n{after}"
    );
    // And the pre-C1 owner's own keys still round-trip.
    assert!(after.contains("ai_provider = \"OpenRouter\""), "got:\n{after}");
    assert!(after.contains("preset = \"Matrix\""), "got:\n{after}");
    std::fs::remove_dir_all(&dir).ok();
}

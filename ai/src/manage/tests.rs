use super::*;

use crate::aistate;
use crate::client::{CredentialEnvelope, CredentialError, CredentialStore, StoreError};

/// The state read these tests were written
/// against, in its A7d form: the tests read
/// the AI owner's slice (through `aistate`)
/// and assert over its `.ai` fields exactly
/// as they did over the host's whole-file
/// load — every assertion here reads the
/// slice alone, and the slice is what the
/// management layer writes.
struct LoadedState {
    ai: aistate::AiSlice,
}

fn load_state(path: &Path) -> LoadedState {
    LoadedState {
        ai: aistate::load_from_path(path),
    }
}

#[test]
fn a6g_completion_generated_credential_id_slugs_and_suffixes() {
    // The generated id is internal: slug of the
    // provider name + `-main`; a collision with
    // ANY existing reference — including a
    // SHADOWED twin's (the un-deduped view) and
    // a state fallback's — advances the suffix.
    let dir = test_dir("a6g-genid");
    let ai_path = write(
        &dir,
        "ai.toml",
        "[[providers]]\nname = \"Vault\"\nbase_url = \"http://a/v1\"\nauth = \"stored\"\ncredential = \"vault-main\"\n\n[[providers]]\nname = \"Vault\"\nbase_url = \"http://b/v1\"\nauth = \"stored\"\ncredential = \"vault-main-2\"\n",
    );
    let state_path = write(
        &dir,
        "state.toml",
        "[[ai_providers]]\nname = \"Cellar\"\nbase_url = \"http://c/v1\"\nauth = \"stored\"\ncredential = \"cellar-main\"\n",
    );
    assert_eq!(
        generate_credential_id(&ai_path, &state_path, "Fresh Provider"),
        "fresh-provider-main"
    );
    assert_eq!(
        generate_credential_id(&ai_path, &state_path, "Vault"),
        "vault-main-3",
        "both the effective and the shadowed vault-main references count"
    );
    assert_eq!(
        generate_credential_id(&ai_path, &state_path, "Cellar"),
        "cellar-main-2",
        "a state fallback's reference counts"
    );
    assert_eq!(
        generate_credential_id(&ai_path, &state_path, "!!!"),
        "provider-main",
        "a name with no alphanumerics still mints a non-empty id"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gev-manage-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn provider(name: &str, base_url: &str) -> Provider {
    Provider {
        name: name.to_string(),
        base_url: base_url.to_string(),
        model: "m1".to_string(),
        api_key_env: "KEY_ENV".to_string(),
        auth: AuthMethod::Env,
        credential: String::new(),
    }
}

fn stored_provider(name: &str, base_url: &str, credential: &str) -> Provider {
    Provider {
        auth: AuthMethod::Stored,
        credential: credential.to_string(),
        api_key_env: String::new(),
        ..provider(name, base_url)
    }
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

/// A state file holding one fallback entry
/// in the renderer's own shape.
fn fallback_block(name: &str, base_url: &str) -> String {
    format!(
        "\n[[ai_providers]]\nname = \"{name}\"\nbase_url = \"{base_url}\"\napi_key_env = \"KEY_ENV\"\nmodel = \"m1\"\n"
    )
}

fn stored_fallback_block(name: &str, base_url: &str, credential: &str) -> String {
    format!(
        "\n[[ai_providers]]\nname = \"{name}\"\nbase_url = \"{base_url}\"\napi_key_env = \"\"\nauth = \"stored\"\ncredential = \"{credential}\"\nmodel = \"m1\"\n"
    )
}

const ELIGIBLE_AI: &str = "# my providers\n[[providers]]\nname = \"Existing\"\nbase_url = \"https://existing.test/v1\"\napi_key_env = \"EXISTING_KEY\"\nmodel = \"m0\"\n";

// ---- add ----

#[test]
fn a6f2_add_appends_to_an_eligible_ai_toml_and_activates() {
    let dir = test_dir("add-append");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = dir.join("state.toml");
    let outcome = add_provider(&ai, &state_path, &provider("NewOne", "https://new.test/v1"));
    assert!(
        matches!(
            outcome.definition,
            AddDefinition::Appended {
                durability_uncertain: false
            }
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(
        outcome.selection,
        SelectionHalf::Landed {
            durability_uncertain: false
        }
    );
    let text = std::fs::read_to_string(&ai).unwrap();
    assert!(text.starts_with(ELIGIBLE_AI), "original bytes preserved");
    assert!(text.contains("name = \"NewOne\""));
    let state = load_state(&state_path);
    assert_eq!(state.ai.provider.as_deref(), Some("NewOne"));
    assert!(state.ai.providers.is_empty(), "nothing fell back to state");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn e1_add_for_profile_writes_no_global_selection() {
    // E1 (§11.4): the profile-scoped add must not
    // perform the legacy activation — the global
    // pick stays where it was, OTHER providers'
    // removal blocks stay standing, and only the
    // added provider's own block lifts.
    let dir = test_dir("e1-add-scoped");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = dir.join("state.toml");
    std::fs::write(
        &state_path,
        "ai_provider = \"Existing\"\n\n[[ai_blocked]]\nname = \"Other\"\nreason = \"provider \\\"Other\\\" was removed\"\n\n[[ai_blocked]]\nname = \"NewOne\"\nreason = \"provider \\\"NewOne\\\" was removed\"\n",
    )
    .unwrap();
    let outcome =
        add_provider_for_profile(&ai, &state_path, &provider("NewOne", "https://new.test/v1"));
    assert!(
        matches!(outcome.definition, AddDefinition::Appended { .. }),
        "{:?}",
        outcome.definition
    );
    let state = load_state(&state_path);
    assert_eq!(
        state.ai.provider.as_deref(),
        Some("Existing"),
        "the global pick did not move"
    );
    let blocked: Vec<&str> = state.ai.blocked.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(blocked, ["Other"], "only the added provider's block lifted");
    let text = std::fs::read_to_string(&ai).unwrap();
    assert!(text.contains("name = \"NewOne\""), "the definition landed");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_add_falls_back_to_state_when_the_gate_is_ineligible() {
    let dir = test_dir("add-state");
    let ai_text = "[hand]\nx = 1\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = dir.join("state.toml");
    let outcome = add_provider(&ai, &state_path, &provider("Fallback", "https://fb.test/v1"));
    assert!(
        matches!(
            outcome.definition,
            AddDefinition::StoredInState {
                durability_uncertain: false
            }
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(
        outcome.selection,
        SelectionHalf::Landed {
            durability_uncertain: false
        },
        "activation rides the state transaction"
    );
    assert_eq!(std::fs::read_to_string(&ai).unwrap(), ai_text, "ai.toml untouched");
    let state = load_state(&state_path);
    assert_eq!(state.ai.providers.len(), 1);
    assert_eq!(state.ai.providers[0].name, "Fallback");
    assert_eq!(state.ai.provider.as_deref(), Some("Fallback"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_add_rejects_a_duplicate_in_the_file_case_insensitively() {
    let dir = test_dir("add-dup-file");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = dir.join("state.toml");
    let outcome = add_provider(&ai, &state_path, &provider("existing", "https://other.test/v1"));
    assert!(
        matches!(
            outcome.definition,
            AddDefinition::Rejected(ValidationFailure::DuplicateName {
                existing_home: Home::AiToml,
                ..
            })
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(outcome.selection, SelectionHalf::NotAttempted);
    assert_eq!(std::fs::read_to_string(&ai).unwrap(), ELIGIBLE_AI);
    assert!(!state_path.exists(), "a refused add writes nothing anywhere");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_add_rejects_a_duplicate_that_lives_only_in_state() {
    // The cross-home decision point: the
    // append transaction's validation reads
    // the state fallbacks, so a name the file
    // does not contain is still refused
    // before the block is written.
    let dir = test_dir("add-dup-state");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = write(&dir, "state.toml", &fallback_block("Dupe", "https://dupe.test/v1"));
    let outcome = add_provider(&ai, &state_path, &provider("DUPE", "https://other.test/v1"));
    assert!(
        matches!(
            outcome.definition,
            AddDefinition::Rejected(ValidationFailure::DuplicateName {
                existing_home: Home::State,
                ..
            })
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(std::fs::read_to_string(&ai).unwrap(), ELIGIBLE_AI);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_add_to_state_rejects_a_duplicate_that_lives_only_in_the_file() {
    // The other direction: the gate refuses
    // (a foreign table), the add falls to the
    // state home, and the state transaction's
    // validation reads the file and refuses.
    let dir = test_dir("add-dup-cross");
    let ai_text = "[hand]\nx = 1\n\n[[providers]]\nname = \"FileDupe\"\nbase_url = \"https://fd.test/v1\"\napi_key_env = \"K\"\nmodel = \"m\"\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = dir.join("state.toml");
    let outcome = add_provider(&ai, &state_path, &provider("filedupe", "https://other.test/v1"));
    assert!(
        matches!(
            outcome.definition,
            AddDefinition::Rejected(ValidationFailure::DuplicateName {
                existing_home: Home::AiToml,
                ..
            })
        ),
        "{:?}",
        outcome.definition
    );
    assert!(!state_path.exists(), "the refused state add wrote nothing");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_case_differing_names_coexist_in_the_merge_but_not_under_management() {
    // The OD-1 (I-3) asymmetry, pinned: the
    // merge is case-sensitive (both entries
    // are effective), management validation
    // is case-insensitive (a third spelling
    // is refused).
    let dir = test_dir("add-i3");
    let ai = write(
        &dir,
        "ai.toml",
        "[[providers]]\nname = \"Stub\"\nbase_url = \"https://a.test/v1\"\napi_key_env = \"K\"\nmodel = \"m\"\n",
    );
    let state_path = write(&dir, "state.toml", &fallback_block("STUB", "https://b.test/v1"));
    let file = AiProviders::load_from(&ai);
    let state = load_state(&state_path);
    let effective = effective_list(&file, &state.ai.providers);
    assert_eq!(effective.len(), 2, "the merge keeps both spellings");
    let outcome = add_provider(&ai, &state_path, &provider("stub", "https://c.test/v1"));
    assert!(
        matches!(
            outcome.definition,
            AddDefinition::Rejected(ValidationFailure::DuplicateName { .. })
        ),
        "{:?}",
        outcome.definition
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_add_rejects_invalid_definitions_without_writing() {
    let dir = test_dir("add-invalid");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = dir.join("state.toml");
    let mut empty_name = provider("", "https://x.test/v1");
    empty_name.name = "  ".to_string();
    assert!(matches!(
        add_provider(&ai, &state_path, &empty_name).definition,
        AddDefinition::Rejected(ValidationFailure::EmptyName)
    ));
    let empty_url = provider("Named", "  ");
    assert!(matches!(
        add_provider(&ai, &state_path, &empty_url).definition,
        AddDefinition::Rejected(ValidationFailure::EmptyBaseUrl)
    ));
    let stored = stored_provider("Stored", "https://x.test/v1", "  ");
    assert!(matches!(
        add_provider(&ai, &state_path, &stored).definition,
        AddDefinition::Rejected(ValidationFailure::StoredWithoutCredential)
    ));
    assert_eq!(std::fs::read_to_string(&ai).unwrap(), ELIGIBLE_AI);
    assert!(!state_path.exists());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_add_normalizes_like_the_parsers() {
    let dir = test_dir("add-normalize");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = dir.join("state.toml");
    let outcome = add_provider(
        &ai,
        &state_path,
        &provider("  Padded  ", "https://pad.test/v1/"),
    );
    assert!(matches!(outcome.definition, AddDefinition::Appended { .. }));
    let text = std::fs::read_to_string(&ai).unwrap();
    assert!(text.contains("name = \"Padded\""), "{text}");
    assert!(text.contains("base_url = \"https://pad.test/v1\""), "{text}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_add_retry_resolves_already_committed_in_both_homes() {
    // File home: the gate's exact-presence
    // check resolves the retry.
    let dir = test_dir("add-retry-file");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = dir.join("state.toml");
    let p = provider("Once", "https://once.test/v1");
    assert!(matches!(
        add_provider(&ai, &state_path, &p).definition,
        AddDefinition::Appended { .. }
    ));
    let second = add_provider(&ai, &state_path, &p);
    assert!(
        matches!(second.definition, AddDefinition::AlreadyCommitted),
        "{:?}",
        second.definition
    );
    let text = std::fs::read_to_string(&ai).unwrap();
    assert_eq!(text.matches("name = \"Once\"").count(), 1, "no duplicate entry");
    std::fs::remove_dir_all(&dir).ok();

    // State home: the exact fallback resolves
    // the retry the same way.
    let dir = test_dir("add-retry-state");
    let ai = write(&dir, "ai.toml", "[hand]\nx = 1\n");
    let state_path = dir.join("state.toml");
    assert!(matches!(
        add_provider(&ai, &state_path, &p).definition,
        AddDefinition::StoredInState { .. }
    ));
    let second = add_provider(&ai, &state_path, &p);
    assert!(
        matches!(second.definition, AddDefinition::AlreadyCommitted),
        "{:?}",
        second.definition
    );
    let state = load_state(&state_path);
    assert_eq!(state.ai.providers.len(), 1);
    assert_eq!(state.ai.provider.as_deref(), Some("Once"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_add_append_failure_never_falls_back_to_state() {
    // ai.toml's parent is a regular file: no
    // lock can be created there. The failure
    // is reported as the failure it is — the
    // state home is NOT written as a silent
    // substitute. (A6f-3: the management lock
    // is acquired first, so this condition
    // now surfaces in its taxonomy rather
    // than the append's; the pin's substance
    // — a typed failure, nothing written
    // anywhere — is unchanged.)
    let dir = test_dir("add-append-fail");
    let blocker = write(&dir, "blocker", "not a directory");
    let ai = blocker.join("ai.toml");
    let state_path = dir.join("state.toml");
    let outcome = add_provider(&ai, &state_path, &provider("Nope", "https://x.test/v1"));
    assert!(
        matches!(
            outcome.definition,
            AddDefinition::Failed(ManageFailure::ManagementLockUnavailable(_))
        ),
        "{:?}",
        outcome.definition
    );
    assert!(!state_path.exists());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_add_state_failure_is_a_failure_not_a_fallback() {
    let dir = test_dir("add-state-fail");
    let ai = write(&dir, "ai.toml", "[hand]\nx = 1\n");
    let blocker = write(&dir, "blocker", "not a directory");
    let state_path = blocker.join("state.toml");
    let outcome = add_provider(&ai, &state_path, &provider("Nope", "https://x.test/v1"));
    assert!(
        matches!(outcome.definition, AddDefinition::Failed(ManageFailure::State(_))),
        "{:?}",
        outcome.definition
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_add_activation_pending_is_a_distinct_half_and_a_retry_completes_it() {
    // Hold the state lock: the definition
    // (ai.toml) lands, the activation
    // (preference class) cannot — the outcome
    // reports the two halves distinctly, and
    // a re-attempt resolves the definition as
    // already-committed and lands the pick.
    let dir = test_dir("add-pending");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = dir.join("state.toml");
    let mut lock_name = state_path.as_os_str().to_owned();
    lock_name.push(".lock");
    let lock_file = std::fs::File::create(PathBuf::from(lock_name)).unwrap();
    lock_file.lock().unwrap();
    let p = provider("Pending", "https://pending.test/v1");
    let outcome = add_provider(&ai, &state_path, &p);
    assert!(
        matches!(outcome.definition, AddDefinition::Appended { .. }),
        "{:?}",
        outcome.definition
    );
    assert_eq!(outcome.selection, SelectionHalf::Pending);
    drop(lock_file);
    let retry = add_provider(&ai, &state_path, &p);
    assert!(matches!(retry.definition, AddDefinition::AlreadyCommitted));
    assert_eq!(
        retry.selection,
        SelectionHalf::Landed {
            durability_uncertain: false
        }
    );
    let state = load_state(&state_path);
    assert_eq!(state.ai.provider.as_deref(), Some("Pending"));
    std::fs::remove_dir_all(&dir).ok();
}

// ---- edit ----

#[test]
fn a6f2_edit_state_provider_changes_only_the_named_fields() {
    let dir = test_dir("edit-basic");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = write(&dir, "state.toml", &fallback_block("Target", "https://t.test/v1"));
    let edit = ProviderEdit {
        base_url: Some("https://t2.test/v1/".to_string()),
        model: Some("m2".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Target", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Edited {
                home: Home::State,
                ..
            }
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(outcome.selection, SelectionHalf::NotApplicable);
    let state = load_state(&state_path);
    let entry = &state.ai.providers[0];
    assert_eq!(entry.base_url, "https://t2.test/v1");
    assert_eq!(entry.model, "m2");
    assert_eq!(entry.api_key_env, "KEY_ENV", "unnamed fields unchanged");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_edit_auth_transitions_follow_interpret_auth() {
    let dir = test_dir("edit-auth");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = write(&dir, "state.toml", &fallback_block("Target", "https://t.test/v1"));
    // stored without a credential reference:
    // refused, definition untouched.
    let edit = ProviderEdit {
        auth: Some("stored".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Target", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Rejected(ValidationFailure::InvalidAuth(_))
        ),
        "{:?}",
        outcome.definition
    );
    // An unrecognized method value: refused.
    let edit = ProviderEdit {
        auth: Some("bogus".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Target", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Rejected(ValidationFailure::InvalidAuth(_))
        ),
        "{:?}",
        outcome.definition
    );
    let state = load_state(&state_path);
    assert_eq!(state.ai.providers[0].auth, AuthMethod::Env, "no silent method change");
    // stored WITH a reference: lands.
    let edit = ProviderEdit {
        auth: Some("stored".to_string()),
        credential: Some("cred-1".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Target", None, &edit, None);
    assert!(
        matches!(outcome.definition, EditDefinition::Edited { .. }),
        "{:?}",
        outcome.definition
    );
    let state = load_state(&state_path);
    assert_eq!(state.ai.providers[0].auth, AuthMethod::Stored);
    assert_eq!(state.ai.providers[0].credential, "cred-1");
    // Emptying the reference under `stored`
    // (no method change named): refused.
    let edit = ProviderEdit {
        credential: Some("  ".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Target", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Rejected(ValidationFailure::StoredWithoutCredential)
        ),
        "{:?}",
        outcome.definition
    );
    let state = load_state(&state_path);
    assert_eq!(state.ai.providers[0].credential, "cred-1");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_edit_base_url_on_a_stored_provider_reports_the_rebind_fact() {
    let dir = test_dir("edit-rebind");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = write(
        &dir,
        "state.toml",
        &stored_fallback_block("Vault", "https://old.test/v1", "cred-1"),
    );
    let edit = ProviderEdit {
        base_url: Some("https://new.test/v1".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Vault", None, &edit, None);
    assert!(
        matches!(outcome.definition, EditDefinition::Edited { .. }),
        "{:?}",
        outcome.definition
    );
    assert!(
        outcome.facts.origin_rebind_required,
        "the outcome carries the origin-rebinding consequence as a fact"
    );
    let state = load_state(&state_path);
    assert_eq!(state.ai.providers[0].base_url, "https://new.test/v1");
    assert_eq!(
        state.ai.providers[0].credential, "cred-1",
        "the reference itself is untouched — A6f does not re-bind"
    );
    std::fs::remove_dir_all(&dir).ok();
}

struct FakeStore {
    present: Vec<String>,
    error: Option<CredentialError>,
}

impl CredentialStore for FakeStore {
    fn resolve_credential(&self, _reference: &str) -> Result<String, StoreError> {
        Err(StoreError::Unavailable)
    }

    fn get_credential(&self, reference: &str) -> Result<CredentialEnvelope, CredentialError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if self.present.iter().any(|r| r == reference) {
            Ok(CredentialEnvelope::new("https://t.test", "sk-fake").unwrap())
        } else {
            Err(CredentialError::Absent)
        }
    }
}

#[test]
fn a6f2_edit_credential_change_reports_resolvability_as_a_fact() {
    let dir = test_dir("edit-cred-fact");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = write(
        &dir,
        "state.toml",
        &stored_fallback_block("Vault", "https://t.test/v1", "cred-old"),
    );
    let edit = ProviderEdit {
        credential: Some("cred-new".to_string()),
        ..ProviderEdit::default()
    };
    let store = FakeStore {
        present: vec!["cred-new".to_string()],
        error: None,
    };
    let outcome = edit_provider(&ai, &state_path, "Vault", None, &edit, Some(&store));
    assert_eq!(outcome.facts.credential_resolves, Some(true));
    // Absent under the new reference: the
    // edit still lands; the fact says false.
    let edit = ProviderEdit {
        credential: Some("cred-missing".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Vault", None, &edit, Some(&store));
    assert!(
        matches!(outcome.definition, EditDefinition::Edited { .. }),
        "an unresolvable reference is a fact, not a refusal"
    );
    assert_eq!(outcome.facts.credential_resolves, Some(false));
    // A store that cannot answer: unknown,
    // not false.
    let store = FakeStore {
        present: vec![],
        error: Some(CredentialError::Unavailable),
    };
    let edit = ProviderEdit {
        credential: Some("cred-third".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Vault", None, &edit, Some(&store));
    assert_eq!(outcome.facts.credential_resolves, None);
    // No store supplied: no fact.
    let edit = ProviderEdit {
        credential: Some("cred-fourth".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Vault", None, &edit, None);
    assert_eq!(outcome.facts.credential_resolves, None);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_edit_of_a_file_provider_lands_via_the_span_writer() {
    // The A6f-2 report-and-point pin, flipped
    // by A6f-3's adoption (OD-2/OD-6): the
    // edit now LANDS in ai.toml through the
    // span writer — only the model line
    // changes — and the state file is
    // untouched (a non-rename edit has no
    // selection component).
    let dir = test_dir("edit-rap");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = write(&dir, "state.toml", "preset = \"Matrix\"\n");
    let before = std::fs::read_to_string(&state_path).unwrap();
    let edit = ProviderEdit {
        model: Some("m9".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Existing", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Edited {
                home: Home::AiToml,
                durability_uncertain: false
            }
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(outcome.selection, SelectionHalf::NotApplicable);
    assert_eq!(std::fs::read_to_string(&state_path).unwrap(), before);
    let expected = ELIGIBLE_AI.replace("model = \"m0\"", "model = \"m9\"");
    assert_eq!(std::fs::read_to_string(&ai).unwrap(), expected);
    // A retry of the same edit resolves
    // already-applied by parsed state.
    let outcome = edit_provider(&ai, &state_path, "Existing", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::AlreadyApplied { home: Home::AiToml }
        ),
        "{:?}",
        outcome.definition
    );
    // Addressed at ai.toml but defined only
    // in state: a plain absence, never an
    // edit at the wrong home.
    let state_path2 = write(
        &dir,
        "state2.toml",
        &fallback_block("OnlyState", "https://s.test/v1"),
    );
    let outcome = edit_provider(
        &ai,
        &state_path2,
        "OnlyState",
        Some(Home::AiToml),
        &edit,
        None,
    );
    assert!(
        matches!(outcome.definition, EditDefinition::NotFound),
        "{:?}",
        outcome.definition
    );
    std::fs::remove_dir_all(&dir).ok();
}

const SELECTOR_AI: &str = "provider = \"Two\"\n\n[[providers]]\nname = \"One\"\nbase_url = \"https://one.test/v1\"\napi_key_env = \"ONE_KEY\"\nmodel = \"m1\"\n\n[[providers]]\nname = \"Two\"\nbase_url = \"https://two.test/v1\"\napi_key_env = \"TWO_KEY\"\nmodel = \"m2\"\n";

#[test]
fn a6f3_file_rename_migrates_the_selector_pick_and_override() {
    // Carried requirement 3, file home: the
    // selector names the renamed provider, so
    // it migrates — riding the definition
    // transaction (the file shows the new
    // name in both places, atomically) — and
    // the state pick/override follow in the
    // selection phase.
    let dir = test_dir("edit-file-rename-selector");
    let ai = write(&dir, "ai.toml", SELECTOR_AI);
    let state_path = write(
        &dir,
        "state.toml",
        "ai_provider = \"Two\"\n\n[ai_models]\n\"Two\" = \"custom-m\"\n",
    );
    let edit = ProviderEdit {
        new_name: Some("TwoEU".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Two", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Edited { home: Home::AiToml, .. }
        ),
        "{:?}",
        outcome.definition
    );
    assert!(outcome.facts.selector_migrated);
    assert_eq!(
        outcome.selection,
        SelectionHalf::Landed {
            durability_uncertain: false
        }
    );
    let text = std::fs::read_to_string(&ai).unwrap();
    assert!(text.contains("provider = \"TwoEU\""), "{text}");
    assert!(text.contains("name = \"TwoEU\""));
    let parsed = AiProviders::from_toml_str(&text);
    assert_eq!(parsed.preferred.as_deref(), Some("TwoEU"));
    assert_eq!(parsed.list.len(), 2);
    let state = load_state(&state_path);
    assert_eq!(state.ai.provider.as_deref(), Some("TwoEU"));
    assert_eq!(state.ai.model_for("TwoEU"), Some("custom-m"));
    assert_eq!(state.ai.model_for("Two"), None);
    // A retry resolves already-applied and
    // reports no fresh migration.
    let outcome = edit_provider(&ai, &state_path, "Two", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::AlreadyApplied { home: Home::AiToml }
        ),
        "{:?}",
        outcome.definition
    );
    assert!(!outcome.facts.selector_migrated);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_file_rename_leaves_a_selector_naming_another_provider() {
    // The selector names "One"; renaming "Two"
    // is not the selector's business.
    let dir = test_dir("edit-file-rename-selector-other");
    let ai_text = SELECTOR_AI.replace("provider = \"Two\"", "provider = \"One\"");
    let ai = write(&dir, "ai.toml", &ai_text);
    let state_path = dir.join("state.toml");
    let edit = ProviderEdit {
        new_name: Some("TwoEU".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Two", None, &edit, None);
    assert!(matches!(
        outcome.definition,
        EditDefinition::Edited { home: Home::AiToml, .. }
    ));
    assert!(!outcome.facts.selector_migrated);
    let text = std::fs::read_to_string(&ai).unwrap();
    assert!(text.contains("provider = \"One\""), "{text}");
    assert_eq!(
        AiProviders::from_toml_str(&text).preferred.as_deref(),
        Some("One")
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_state_rename_migrates_the_ai_toml_selector() {
    // Carried requirement 3, state home: the
    // definition transaction cannot carry the
    // selector (different file), so the
    // migration runs as a selection-phase span
    // transaction — and lands.
    let dir = test_dir("edit-state-rename-selector");
    let ai = write(&dir, "ai.toml", SELECTOR_AI);
    let state_path = write(
        &dir,
        "state.toml",
        &fallback_block("Beta", "https://beta.test/v1"),
    );
    // Point the selector at the state
    // provider for this scenario.
    let ai_text = SELECTOR_AI.replace("provider = \"Two\"", "provider = \"Beta\"");
    std::fs::write(&ai, &ai_text).unwrap();
    let edit = ProviderEdit {
        new_name: Some("BetaEU".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Beta", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Edited { home: Home::State, .. }
        ),
        "{:?}",
        outcome.definition
    );
    assert!(outcome.facts.selector_migrated);
    assert_eq!(
        outcome.selection,
        SelectionHalf::Landed {
            durability_uncertain: false
        }
    );
    let text = std::fs::read_to_string(&ai).unwrap();
    assert!(text.contains("provider = \"BetaEU\""), "{text}");
    // The file's provider definitions are
    // untouched by the selector write.
    assert_eq!(AiProviders::from_toml_str(&text).list.len(), 2);
    let state = load_state(&state_path);
    assert_eq!(state.ai.providers[0].name, "BetaEU");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_state_rename_with_an_unprovable_selector_fails_only_the_selection_half() {
    // The selector uses a quoted key: the
    // parser reads it, the writer cannot
    // locate it. §7: the definition half
    // stands (the rename landed in state);
    // the selection half reports the failure
    // distinctly, and the file is unchanged.
    let dir = test_dir("edit-state-rename-selector-unmanaged");
    let ai_text = SELECTOR_AI.replace("provider = \"Two\"", "\"provider\" = \"Beta\"");
    let ai = write(&dir, "ai.toml", &ai_text);
    let state_path = write(
        &dir,
        "state.toml",
        &fallback_block("Beta", "https://beta.test/v1"),
    );
    let edit = ProviderEdit {
        new_name: Some("BetaEU".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Beta", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Edited { home: Home::State, .. }
        ),
        "{:?}",
        outcome.definition
    );
    assert!(!outcome.facts.selector_migrated);
    assert!(
        matches!(outcome.selection, SelectionHalf::Failed(_)),
        "{:?}",
        outcome.selection
    );
    assert_eq!(std::fs::read_to_string(&ai).unwrap(), ai_text);
    let state = load_state(&state_path);
    assert_eq!(state.ai.providers[0].name, "BetaEU");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_edit_of_an_unprovable_file_entry_is_unmanaged_and_writes_nothing() {
    // A quoted `name` key: the parser reads
    // the entry, the writer cannot locate its
    // field line — the per-entry unmanaged
    // boundary, surfaced as a typed outcome.
    let dir = test_dir("edit-file-unmanaged");
    let ai_text = "[[providers]]\n\"name\" = \"Quoted\"\nbase_url = \"https://q.test/v1\"\nmodel = \"qm\"\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = dir.join("state.toml");
    let edit = ProviderEdit {
        model: Some("qm2".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Quoted", None, &edit, None);
    match &outcome.definition {
        EditDefinition::Unmanaged { home, reason } => {
            assert_eq!(*home, Home::AiToml);
            assert!(reason.contains("name"), "{reason}");
        }
        other => panic!("expected Unmanaged, got {other:?}"),
    }
    assert_eq!(outcome.selection, SelectionHalf::NotAttempted);
    assert_eq!(std::fs::read_to_string(&ai).unwrap(), ai_text);
    assert!(!state_path.exists(), "an unmanaged edit writes nothing anywhere");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_file_edit_validation_runs_inside_the_transaction() {
    let dir = test_dir("edit-file-validation");
    let ai = write(&dir, "ai.toml", SELECTOR_AI);
    let state_path = dir.join("state.toml");
    // A rename onto an existing file name is
    // a duplicate refusal; the file is
    // unchanged.
    let edit = ProviderEdit {
        new_name: Some("one".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Two", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Rejected(ValidationFailure::DuplicateName {
                existing_home: Home::AiToml,
                ..
            })
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(std::fs::read_to_string(&ai).unwrap(), SELECTOR_AI);
    // An edit whose result empties the
    // endpoint is refused the same way.
    let edit = ProviderEdit {
        base_url: Some(String::new()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Two", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Rejected(ValidationFailure::EmptyBaseUrl)
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(std::fs::read_to_string(&ai).unwrap(), SELECTOR_AI);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_edit_not_found_and_shadowed_fact() {
    let dir = test_dir("edit-shadow");
    let ai = write(
        &dir,
        "ai.toml",
        "[[providers]]\nname = \"Stub\"\nbase_url = \"https://file.test/v1\"\napi_key_env = \"K\"\nmodel = \"mf\"\n",
    );
    let state_path = write(&dir, "state.toml", &fallback_block("Stub", "https://state.test/v1"));
    let edit = ProviderEdit {
        model: Some("m2".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Ghost", None, &edit, None);
    assert!(matches!(outcome.definition, EditDefinition::NotFound));
    // The shadowed fallback is editable in
    // its home; the outcome says it is
    // shadowed (the effective provider is
    // the file's, unchanged).
    let outcome = edit_provider(&ai, &state_path, "Stub", Some(Home::State), &edit, None);
    assert!(
        matches!(outcome.definition, EditDefinition::Edited { .. }),
        "{:?}",
        outcome.definition
    );
    assert!(outcome.facts.shadowed);
    let file = AiProviders::load_from(&ai);
    let state = load_state(&state_path);
    let effective = effective_list(&file, &state.ai.providers);
    assert_eq!(effective[0].model, "mf", "the file's definition still stands effective");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_rename_migrates_the_pick_and_the_override() {
    let dir = test_dir("rename-migrate");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_text = format!(
        "ai_provider = \"Old\"\n\n[ai_models]\nOld = \"mx\"\n{}",
        fallback_block("Old", "https://old.test/v1")
    );
    let state_path = write(&dir, "state.toml", &state_text);
    let edit = ProviderEdit {
        new_name: Some("New".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Old", None, &edit, None);
    assert!(
        matches!(outcome.definition, EditDefinition::Edited { .. }),
        "{:?}",
        outcome.definition
    );
    assert_eq!(
        outcome.selection,
        SelectionHalf::Landed {
            durability_uncertain: false
        },
        "the migration rides the rename's transaction"
    );
    let state = load_state(&state_path);
    assert_eq!(state.ai.providers[0].name, "New");
    assert_eq!(state.ai.provider.as_deref(), Some("New"), "the pick followed");
    assert_eq!(state.ai.model_for("New"), Some("mx"), "the override followed");
    assert_eq!(state.ai.model_for("Old"), None);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_rename_rejects_a_taken_target_in_either_home() {
    let dir = test_dir("rename-dup");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_text = format!(
        "{}{}",
        fallback_block("Alpha", "https://a.test/v1"),
        fallback_block("Beta", "https://b.test/v1")
    );
    let state_path = write(&dir, "state.toml", &state_text);
    let before = std::fs::read_to_string(&state_path).unwrap();
    // Same home, differing only by case.
    let edit = ProviderEdit {
        new_name: Some("beta".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Alpha", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Rejected(ValidationFailure::DuplicateName {
                existing_home: Home::State,
                ..
            })
        ),
        "{:?}",
        outcome.definition
    );
    // The other home.
    let edit = ProviderEdit {
        new_name: Some("Existing".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Alpha", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::Rejected(ValidationFailure::DuplicateName {
                existing_home: Home::AiToml,
                ..
            })
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(std::fs::read_to_string(&state_path).unwrap(), before, "nothing written");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_rename_retry_resolves_already_applied() {
    let dir = test_dir("rename-retry");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = write(&dir, "state.toml", &fallback_block("Old", "https://old.test/v1"));
    let edit = ProviderEdit {
        new_name: Some("New".to_string()),
        model: Some("m2".to_string()),
        ..ProviderEdit::default()
    };
    let first = edit_provider(&ai, &state_path, "Old", None, &edit, None);
    assert!(matches!(first.definition, EditDefinition::Edited { .. }));
    let retry = edit_provider(&ai, &state_path, "Old", None, &edit, None);
    assert!(
        matches!(
            retry.definition,
            EditDefinition::AlreadyApplied {
                home: Home::State
            }
        ),
        "{:?}",
        retry.definition
    );
    let state = load_state(&state_path);
    assert_eq!(state.ai.providers.len(), 1);
    assert_eq!(state.ai.providers[0].name, "New");
    assert_eq!(state.ai.providers[0].model, "m2");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_edit_with_no_changes_resolves_already_applied() {
    let dir = test_dir("edit-noop");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = write(&dir, "state.toml", &fallback_block("Target", "https://t.test/v1"));
    let before = std::fs::read_to_string(&state_path).unwrap();
    let edit = ProviderEdit {
        model: Some("m1".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Target", None, &edit, None);
    assert!(
        matches!(
            outcome.definition,
            EditDefinition::AlreadyApplied { .. }
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(std::fs::read_to_string(&state_path).unwrap(), before);
    std::fs::remove_dir_all(&dir).ok();
}

// ---- remove ----

#[test]
fn a6f2_remove_clears_the_pick_and_drops_the_override_in_the_same_transaction() {
    let dir = test_dir("remove-cleanup");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_text = format!(
        "ai_provider = \"Gone\"\n\n[ai_models]\nGone = \"mx\"\n{}{}",
        fallback_block("Gone", "https://gone.test/v1"),
        fallback_block("Stays", "https://stays.test/v1")
    );
    let state_path = write(&dir, "state.toml", &state_text);
    let outcome = remove_provider(&ai, &state_path, "Gone", None);
    assert!(
        matches!(
            outcome.definition,
            RemoveDefinition::Removed {
                home: Home::State,
                ..
            }
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(
        outcome.selection,
        SelectionHalf::Landed {
            durability_uncertain: false
        }
    );
    assert!(outcome.pick_cleared);
    assert!(outcome.overrides_dropped);
    assert_eq!(outcome.aftermath, Some(EffectiveAftermath::NameVacated));
    assert_eq!(outcome.credential, CredentialFate::NotApplicable);
    let state = load_state(&state_path);
    assert_eq!(state.ai.provider, None);
    assert_eq!(state.ai.model_for("Gone"), None);
    assert_eq!(state.ai.providers.len(), 1);
    assert_eq!(state.ai.providers[0].name, "Stays");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_remove_promotes_a_shadowed_twin_and_discloses_its_endpoint() {
    // Two same-named fallbacks (a hand-edited
    // state file can hold them; the first is
    // effective, the second shadowed).
    // Removing the effective one promotes
    // the twin — the outcome names the
    // promoted definition's endpoint, because
    // that is where sends now go.
    let dir = test_dir("remove-promote");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_text = format!(
        "{}{}",
        fallback_block("Twin", "https://one.test/v1"),
        fallback_block("Twin", "https://two.test/v1")
    );
    let state_path = write(&dir, "state.toml", &state_text);
    let outcome = remove_provider(&ai, &state_path, "Twin", Some(Home::State));
    assert!(matches!(outcome.definition, RemoveDefinition::Removed { .. }));
    assert_eq!(
        outcome.aftermath,
        Some(EffectiveAftermath::Promoted {
            name: "Twin".to_string(),
            home: Home::State,
            base_url: "https://two.test/v1".to_string(),
        }),
        "promotion is disclosed, with the endpoint that now stands in"
    );
    let state = load_state(&state_path);
    assert_eq!(state.ai.providers.len(), 1);
    assert_eq!(state.ai.providers[0].base_url, "https://two.test/v1");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_remove_of_the_last_definition_discloses_the_restored_default() {
    let dir = test_dir("remove-default");
    let ai = dir.join("ai.toml"); // absent: the parser's set is the built-in alone
    let state_path = write(&dir, "state.toml", &fallback_block("Solo", "https://solo.test/v1"));
    let outcome = remove_provider(&ai, &state_path, "Solo", None);
    assert!(matches!(outcome.definition, RemoveDefinition::Removed { .. }));
    assert_eq!(
        outcome.aftermath,
        Some(EffectiveAftermath::DefaultRestored),
        "emptying the set restores the built-in default — disclosed, never silent"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_remove_of_a_shadowed_fallback_changes_nothing_effective() {
    let dir = test_dir("remove-shadowed");
    let ai = write(
        &dir,
        "ai.toml",
        "[[providers]]\nname = \"Stub\"\nbase_url = \"https://file.test/v1\"\napi_key_env = \"K\"\nmodel = \"mf\"\n",
    );
    let state_path = write(&dir, "state.toml", &fallback_block("Stub", "https://state.test/v1"));
    let outcome = remove_provider(&ai, &state_path, "Stub", Some(Home::State));
    assert!(matches!(outcome.definition, RemoveDefinition::Removed { .. }));
    assert_eq!(outcome.aftermath, Some(EffectiveAftermath::NoEffectiveChange));
    let file = AiProviders::load_from(&ai);
    assert_eq!(file.list[0].base_url, "https://file.test/v1", "the file's definition stands");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_remove_reports_credential_fate_without_deleting_anything() {
    let dir = test_dir("remove-cred");
    let ai = write(
        &dir,
        "ai.toml",
        "[[providers]]\nname = \"FileStore\"\nbase_url = \"https://file.test/v1\"\napi_key_env = \"\"\nauth = \"stored\"\ncredential = \"cred-shared\"\nmodel = \"m1\"\n",
    );
    let state_text = format!(
        "{}{}",
        stored_fallback_block("StateStore", "https://state.test/v1", "cred-shared"),
        stored_fallback_block("Lone", "https://lone.test/v1", "cred-lone")
    );
    let state_path = write(&dir, "state.toml", &state_text);
    let outcome = remove_provider(&ai, &state_path, "StateStore", None);
    assert_eq!(
        outcome.credential,
        CredentialFate::StillReferenced {
            by: vec!["FileStore".to_string()]
        },
        "the shared reference is still in use — by name"
    );
    let outcome = remove_provider(&ai, &state_path, "Lone", None);
    assert_eq!(
        outcome.credential,
        CredentialFate::Orphaned,
        "unreferenced after this removal — reported, and left stored (D7)"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_remove_of_a_file_provider_lands_and_cleans_up() {
    // The A6f-2 report-and-point pin, flipped
    // by A6f-3's adoption (OD-2/OD-6): the
    // removal now LANDS through the span
    // writer, and the cleanup the A6f-2 pin
    // asserted did NOT run (because the
    // provider still existed) now runs —
    // the pick naming the removed provider is
    // cleared by the cleanup transaction.
    let dir = test_dir("remove-rap");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = write(&dir, "state.toml", "ai_provider = \"Existing\"\n");
    let outcome = remove_provider(&ai, &state_path, "Existing", None);
    assert!(
        matches!(
            outcome.definition,
            RemoveDefinition::Removed {
                home: Home::AiToml,
                durability_uncertain: false
            }
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(
        outcome.selection,
        SelectionHalf::Landed {
            durability_uncertain: false
        }
    );
    assert!(outcome.pick_cleared, "the pick named the removed provider");
    assert_eq!(
        outcome.aftermath,
        Some(EffectiveAftermath::DefaultRestored),
        "the file's only entry went away: the default stands in"
    );
    // Requirement 4: the removed provider WAS
    // the selected one (the state pick named
    // it) and the default now stands in — a
    // selection block is recorded for the
    // name even though the pick was cleared,
    // so the default does not silently inherit
    // the removed selection's sends.
    assert!(outcome.selection_blocked);
    let state = load_state(&state_path);
    assert_eq!(state.ai.provider, None, "the pick was cleared");
    assert_eq!(state.ai.blocked.len(), 1);
    assert_eq!(state.ai.blocked[0].name, "Existing");
    assert_eq!(
        AiProviders::load_from(&ai).list,
        vec![Provider::default_openrouter()],
        "the entry is gone from ai.toml"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Assemble the send path exactly as a host
/// does (the panel's open): load the file,
/// build the effective set from the complete
/// state snapshot through the one assembly
/// (A7e — fallbacks merged, recorded blocks
/// threaded, neither omittable), resolve. The
/// pick is the argument, as in the panel's
/// re-resolve, so the snapshot contributes its
/// definitions and blocks while the selection
/// under test stays explicit; the override is
/// `None` at this step, the panel's shape.
fn send_path_cfg(
    ai: &Path,
    state_path: &Path,
    pick: Option<&str>,
) -> crate::client::AiConfig {
    let state = load_state(state_path);
    let parsed = AiProviders::load_from(ai);
    parsed.merged_with_state(&state.ai).resolve(pick, None)
}

#[test]
fn a6f3_remove_file_promotion_of_the_selected_provider_blocks_the_name() {
    // Requirement 4, file home: the file's
    // "Twin" is the selected provider (the
    // state pick names it); removing it
    // promotes the state fallback under the
    // same name. Disclosure AND a block: the
    // outcome names the promotion, and a
    // selection block is recorded for the
    // name.
    let dir = test_dir("remove-file-promotion-block");
    let ai_text = "[[providers]]\nname = \"Twin\"\nbase_url = \"https://file.test/v1\"\napi_key_env = \"TWIN_KEY\"\nmodel = \"m1\"\n\n[[providers]]\nname = \"Other\"\nbase_url = \"https://other.test/v1\"\napi_key_env = \"OTHER_KEY\"\nmodel = \"m2\"\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = write(
        &dir,
        "state.toml",
        &format!(
            "ai_provider = \"Twin\"\n{}",
            fallback_block("Twin", "https://state.test/v1")
        ),
    );
    let outcome = remove_provider(&ai, &state_path, "Twin", None);
    assert!(
        matches!(
            outcome.definition,
            RemoveDefinition::Removed { home: Home::AiToml, .. }
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(
        outcome.aftermath,
        Some(EffectiveAftermath::Promoted {
            name: "Twin".to_string(),
            home: Home::State,
            base_url: "https://state.test/v1".to_string(),
        })
    );
    assert!(outcome.pick_cleared);
    assert!(outcome.selection_blocked, "the block is recorded, not just disclosed");
    let state = load_state(&state_path);
    assert_eq!(state.ai.provider, None);
    assert_eq!(state.ai.blocked.len(), 1);
    assert_eq!(state.ai.blocked[0].name, "Twin");
    assert!(state.ai.blocked[0].reason.contains("https://state.test/v1"));

    // The send path: a resolution FOR the
    // blocked name is the blocked stand-in,
    // and a session holding it refuses the
    // send with the blocked-selection refusal.
    let cfg = send_path_cfg(&ai, &state_path, Some("Twin"));
    assert_eq!(cfg.provider_name, "Twin");
    assert_eq!(cfg.base_url, "", "no endpoint on a blocked config");
    assert!(cfg.selection_block.is_some());
    let mut session = crate::session::Session::new();
    session.set_config(cfg);
    let target = crate::ailog::TargetInfo {
        kind: "document",
        ranges: Vec::new(),
        breadcrumb: String::new(),
    };
    let sent = session.send("anything", Vec::new(), &target);
    assert_eq!(
        sent,
        crate::session::SendOutcome::Refused(
            crate::session::Refusal::SelectedProviderRejected
        )
    );
    // The block is name-scoped: the surviving
    // provider resolves normally.
    let cfg = send_path_cfg(&ai, &state_path, Some("Other"));
    assert_eq!(cfg.provider_name, "Other");
    assert!(cfg.selection_block.is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_remove_state_promotion_blocks_in_the_same_transaction_and_an_edit_lifts_it() {
    // Requirement 4, state home: two state
    // definitions share the name; removing the
    // effective one promotes the other. The
    // pick names the provider, so the block
    // rides the removal's own transaction.
    let dir = test_dir("remove-state-promotion-block");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_text = format!(
        "ai_provider = \"Twin\"\n{}{}",
        fallback_block("Twin", "https://a.test/v1"),
        fallback_block("Twin", "https://b.test/v1")
    );
    let state_path = write(&dir, "state.toml", &state_text);
    let outcome = remove_provider(&ai, &state_path, "Twin", None);
    assert!(matches!(
        outcome.definition,
        RemoveDefinition::Removed { home: Home::State, .. }
    ));
    assert_eq!(
        outcome.aftermath,
        Some(EffectiveAftermath::Promoted {
            name: "Twin".to_string(),
            home: Home::State,
            base_url: "https://b.test/v1".to_string(),
        })
    );
    assert!(outcome.selection_blocked);
    let state = load_state(&state_path);
    assert_eq!(state.ai.blocked.len(), 1);
    // A send for the name refuses...
    let cfg = send_path_cfg(&ai, &state_path, Some("Twin"));
    assert!(cfg.selection_block.is_some());
    // ...until a management operation
    // re-asserts the name's definition: an
    // edit of the promoted provider lifts its
    // block (the repair path).
    let edit = ProviderEdit {
        model: Some("m9".to_string()),
        ..ProviderEdit::default()
    };
    let outcome = edit_provider(&ai, &state_path, "Twin", None, &edit, None);
    assert!(matches!(
        outcome.definition,
        EditDefinition::Edited { home: Home::State, .. }
    ));
    let state = load_state(&state_path);
    assert!(state.ai.blocked.is_empty(), "the edit lifted the block");
    let cfg = send_path_cfg(&ai, &state_path, Some("Twin"));
    assert_eq!(cfg.provider_name, "Twin");
    assert_eq!(cfg.base_url, "https://b.test/v1");
    assert!(cfg.selection_block.is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_remove_file_selector_selected_promotion_clears_the_selector_and_blocks() {
    // Requirements 3+4 together: the ai.toml
    // selector (not the state pick) selects
    // the file's "Twin"; a state twin stands
    // shadowed. The removal clears the
    // selector in the same write that removes
    // the entry, and records the block.
    let dir = test_dir("remove-file-selector-block");
    let ai_text = "provider = \"Twin\"\n\n[[providers]]\nname = \"Twin\"\nbase_url = \"https://file.test/v1\"\napi_key_env = \"TWIN_KEY\"\nmodel = \"m1\"\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = write(
        &dir,
        "state.toml",
        &fallback_block("Twin", "https://state.test/v1"),
    );
    let outcome = remove_provider(&ai, &state_path, "Twin", None);
    assert!(matches!(
        outcome.definition,
        RemoveDefinition::Removed { home: Home::AiToml, .. }
    ));
    assert!(outcome.selector_cleared, "the selector rode the removal's write");
    assert!(outcome.selection_blocked);
    let parsed = AiProviders::load_from(&ai);
    assert_eq!(parsed.preferred, None, "the selector no longer names the name");
    let state = load_state(&state_path);
    assert_eq!(state.ai.blocked.len(), 1);
    assert_eq!(state.ai.blocked[0].name, "Twin");
    // And the name is blocked on the send
    // path even though the selector is gone.
    let cfg = send_path_cfg(&ai, &state_path, Some("Twin"));
    assert!(cfg.selection_block.is_some());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_remove_of_an_unselected_provider_sets_no_block() {
    let dir = test_dir("remove-unselected-no-block");
    let ai_text = "[[providers]]\nname = \"A\"\nbase_url = \"https://a.test/v1\"\napi_key_env = \"A_KEY\"\nmodel = \"m1\"\n\n[[providers]]\nname = \"B\"\nbase_url = \"https://b.test/v1\"\napi_key_env = \"B_KEY\"\nmodel = \"m2\"\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = write(&dir, "state.toml", "ai_provider = \"A\"\n");
    let outcome = remove_provider(&ai, &state_path, "B", None);
    assert!(matches!(
        outcome.definition,
        RemoveDefinition::Removed { home: Home::AiToml, .. }
    ));
    assert_eq!(outcome.aftermath, Some(EffectiveAftermath::NameVacated));
    assert!(!outcome.selection_blocked);
    let state = load_state(&state_path);
    assert!(state.ai.blocked.is_empty());
    assert_eq!(state.ai.provider.as_deref(), Some("A"), "the pick is untouched");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6g_remove_state_namevacated_selected_blocks() {
    // A6g carried requirement 2, state home:
    // the removed fallback was the pick; other
    // definitions remain standing (the file's
    // "Existing", the fallback "Stays"), so the
    // aftermath is NameVacated — and the block
    // is set all the same (A6f-3 set it only
    // for Promoted / DefaultRestored). The
    // removal must not implicitly authorize
    // transmission to whatever stands instead.
    let dir = test_dir("remove-state-namevacated-block");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_text = format!(
        "ai_provider = \"Gone\"\n{}{}",
        fallback_block("Gone", "https://gone.test/v1"),
        fallback_block("Stays", "https://stays.test/v1")
    );
    let state_path = write(&dir, "state.toml", &state_text);
    let outcome = remove_provider(&ai, &state_path, "Gone", None);
    assert!(matches!(
        outcome.definition,
        RemoveDefinition::Removed { home: Home::State, .. }
    ));
    assert_eq!(outcome.aftermath, Some(EffectiveAftermath::NameVacated));
    assert!(outcome.selection_blocked, "the vacated selected name blocks");
    let state = load_state(&state_path);
    assert_eq!(state.ai.blocked.len(), 1);
    assert_eq!(state.ai.blocked[0].name, "Gone");
    assert!(
        state.ai.blocked[0].reason.contains("nothing stands under its name"),
        "the reason states the vacated shape: {}",
        state.ai.blocked[0].reason
    );
    // The pick was cleared by the removal, so
    // the send path reaches the fallthrough —
    // and the guard stops it there rather than
    // handing the session to "Existing".
    let cfg = send_path_cfg(&ai, &state_path, None);
    assert!(
        cfg.selection_block.is_some(),
        "the fallthrough refuses while the block stands"
    );
    // An explicit selection of a standing
    // provider resolves normally (the block is
    // name-scoped).
    let cfg = send_path_cfg(&ai, &state_path, Some("Stays"));
    assert_eq!(cfg.provider_name, "Stays");
    assert!(cfg.selection_block.is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6g_remove_file_namevacated_selector_selected_blocks() {
    // A6g carried requirement 2, file home:
    // the ai.toml selector selects the removed
    // provider; another file provider remains,
    // so the aftermath is NameVacated. The
    // selector is cleared and the block is set
    // by the cleanup transaction.
    let dir = test_dir("remove-file-namevacated-block");
    let ai_text = "provider = \"Gone\"\n\n[[providers]]\nname = \"Gone\"\nbase_url = \"https://gone.test/v1\"\napi_key_env = \"GONE_KEY\"\nmodel = \"m1\"\n\n[[providers]]\nname = \"Stays\"\nbase_url = \"https://stays.test/v1\"\napi_key_env = \"STAYS_KEY\"\nmodel = \"m2\"\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = write(&dir, "state.toml", "");
    let outcome = remove_provider(&ai, &state_path, "Gone", None);
    assert!(matches!(
        outcome.definition,
        RemoveDefinition::Removed { home: Home::AiToml, .. }
    ));
    assert_eq!(outcome.aftermath, Some(EffectiveAftermath::NameVacated));
    assert!(outcome.selector_cleared);
    assert!(outcome.selection_blocked, "the vacated selected name blocks");
    let state = load_state(&state_path);
    assert_eq!(state.ai.blocked.len(), 1);
    assert_eq!(state.ai.blocked[0].name, "Gone");
    // The fallthrough refuses; an explicit
    // selection resolves.
    let cfg = send_path_cfg(&ai, &state_path, None);
    assert!(cfg.selection_block.is_some());
    let cfg = send_path_cfg(&ai, &state_path, Some("Stays"));
    assert_eq!(cfg.provider_name, "Stays");
    assert!(cfg.selection_block.is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6g_select_provider_lifts_its_own_names_block() {
    // A6g carried requirement 1, management
    // half: the removal of the selected "Twin"
    // promoted its shadowed twin and blocked
    // the name (the A6f-3 fixture). An explicit
    // selection of the name through
    // select_provider lifts the block and sets
    // the pick in one transaction — and a send
    // for the name then resolves to the
    // standing definition.
    let dir = test_dir("select-lifts-block");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_text = format!(
        "ai_provider = \"Twin\"\n{}{}",
        fallback_block("Twin", "https://a.test/v1"),
        fallback_block("Twin", "https://b.test/v1")
    );
    let state_path = write(&dir, "state.toml", &state_text);
    let outcome = remove_provider(&ai, &state_path, "Twin", None);
    assert!(outcome.selection_blocked);
    let outcome = select_provider(&ai, &state_path, "Twin");
    assert!(
        matches!(
            outcome,
            SelectOutcome::Landed {
                lifted_block: true,
                ..
            }
        ),
        "{outcome:?}"
    );
    let state = load_state(&state_path);
    assert!(state.ai.blocked.is_empty(), "the block lifted");
    assert_eq!(state.ai.provider.as_deref(), Some("Twin"));
    let cfg = send_path_cfg(&ai, &state_path, Some("Twin"));
    assert_eq!(cfg.provider_name, "Twin");
    assert_eq!(cfg.base_url, "https://b.test/v1");
    assert!(cfg.selection_block.is_none(), "a send resolves after the lift");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6g_select_provider_leaves_other_names_blocks_in_force() {
    // Name-scoping: selecting "Stays" does not
    // touch the block recorded against "Gone";
    // the record outlives the selection, and
    // the fallthrough guard still answers for
    // the blocked name when nothing is
    // selected.
    let dir = test_dir("select-name-scoped");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_text = format!(
        "ai_provider = \"Gone\"\n{}{}",
        fallback_block("Gone", "https://gone.test/v1"),
        fallback_block("Stays", "https://stays.test/v1")
    );
    let state_path = write(&dir, "state.toml", &state_text);
    let outcome = remove_provider(&ai, &state_path, "Gone", None);
    assert!(outcome.selection_blocked);
    let outcome = select_provider(&ai, &state_path, "Stays");
    assert!(
        matches!(
            outcome,
            SelectOutcome::Landed {
                lifted_block: false,
                ..
            }
        ),
        "{outcome:?}"
    );
    let state = load_state(&state_path);
    assert_eq!(state.ai.blocked.len(), 1, "Gone's block stands");
    assert_eq!(state.ai.blocked[0].name, "Gone");
    assert_eq!(state.ai.provider.as_deref(), Some("Stays"));
    // The selection resolves for itself...
    let cfg = send_path_cfg(&ai, &state_path, Some("Stays"));
    assert_eq!(cfg.provider_name, "Stays");
    assert!(cfg.selection_block.is_none());
    // ...while the blocked name, named as a
    // selection again, still refuses.
    let cfg = send_path_cfg(&ai, &state_path, Some("Gone"));
    assert!(cfg.selection_block.is_some());
    std::fs::remove_dir_all(&dir).ok();
}

fn a6g_envelope() -> CredentialEnvelope {
    CredentialEnvelope::new("https://api.example", "sk-test-value").unwrap()
}

/// The file credential store refuses a
/// directory whose descriptor it cannot
/// approve (its posture rule); put the
/// fixture directory under the controlled
/// descriptor on every platform, through the
/// E4 test-support mechanism (0755 on Unix;
/// the controlled ACL on Windows, where a
/// directory created under %TEMP% inherits
/// ACEs the rule rightly refuses — the E1
/// finding). Production enforcement is
/// untouched: the fixture earns approval on
/// the descriptor's merits.
fn a6g_store_dir(tag: &str) -> PathBuf {
    let dir = test_dir(tag);
    crate::gevcard::test_support::apply_controlled_directory_descriptor(&dir)
        .unwrap();
    dir
}

#[test]
fn a6g_setup_credential_requires_consent_for_the_file_backend_and_stores_under_policy() {
    // A6g step 3 (carried requirement 3): the
    // setup wrapper delegates to the E3 flow —
    // consent semantics included. The policy
    // pins the file backend: without approval
    // the flow refuses and stores nothing;
    // with approval the credential lands and
    // the resolver's store reads it back.
    use crate::gevcard::{PlaintextConsent, SetupOutcome, SetupRefusal};
    let dir = a6g_store_dir("setup-credential");
    let ai = write(
        &dir,
        "ai.toml",
        "[[providers]]\nname = \"P\"\nbase_url = \"https://api.example/v1\"\nauth = \"stored\"\ncredential = \"cred-x\"\nmodel = \"m\"\n\n[gevcard]\nstorage = \"file\"\n",
    );
    let envelope = a6g_envelope();
    let outcome = setup_credential(&ai, PlaintextConsent::Withheld, "cred-x", &envelope)
        .expect("the wrapper itself runs");
    assert!(
        matches!(
            outcome,
            SetupOutcome::Refused(SetupRefusal::PlaintextNotApproved)
        ),
        "{outcome:?}"
    );
    let store = crate::gevcard::installed_store(&ai)
        .unwrap()
        .expect("the file policy installs a store");
    assert!(matches!(
        store.get_credential("cred-x"),
        Err(CredentialError::Absent)
    ));
    let outcome = setup_credential(&ai, PlaintextConsent::Approved, "cred-x", &envelope)
        .expect("the wrapper itself runs");
    assert!(
        matches!(outcome, SetupOutcome::Complete { .. }),
        "{outcome:?}"
    );
    let stored = store.get_credential("cred-x").expect("the credential resolves");
    assert_eq!(stored, envelope);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6g_credential_wrappers_take_the_management_lock() {
    // Both wrappers acquire the management
    // lock through the A6f-3 join point: with
    // the lock held, each reports the typed
    // contention failure instead of proceeding.
    use crate::gevcard::PlaintextConsent;
    let dir = test_dir("credential-lock");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = write(&dir, "state.toml", "");
    let guard =
        persist::acquire_lock_guard(&management_lock_target(&ai), Duration::from_secs(30))
            .unwrap();
    let envelope = a6g_envelope();
    let outcome = setup_credential(&ai, PlaintextConsent::Approved, "cred-x", &envelope);
    assert!(
        matches!(outcome, Err(ManageFailure::ManagementLockContended)),
        "{outcome:?}"
    );
    let outcome = delete_stored_credential(&ai, &state_path, "cred-x", "P");
    assert!(
        matches!(outcome, Err(ManageFailure::ManagementLockContended)),
        "{outcome:?}"
    );
    drop(guard);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6g_delete_stored_credential_reports_references_and_store_outcomes() {
    // The deletion wrapper: another provider's
    // reference refuses the deletion (the
    // requester's own does not); with the way
    // clear, the store's own outcome classes
    // are reported as they come.
    use crate::client::StoreDeleteOutcome;
    use crate::gevcard::{PlaintextConsent, SetupOutcome};
    let dir = a6g_store_dir("delete-credential");
    let ai = write(
        &dir,
        "ai.toml",
        "[[providers]]\nname = \"P1\"\nbase_url = \"https://api.example/v1\"\nauth = \"stored\"\ncredential = \"cred-x\"\nmodel = \"m\"\n\n[[providers]]\nname = \"P2\"\nbase_url = \"https://api.example/v1\"\nauth = \"stored\"\ncredential = \"cred-x\"\nmodel = \"m\"\n\n[gevcard]\nstorage = \"file\"\n",
    );
    let state_path = write(&dir, "state.toml", "");
    let envelope = a6g_envelope();
    let setup = setup_credential(&ai, PlaintextConsent::Approved, "cred-x", &envelope)
        .unwrap();
    assert!(
        matches!(setup, SetupOutcome::Complete { .. }),
        "the fixture setup completes, not merely returns: {setup:?}"
    );
    // P2 still references it: refused, named.
    let outcome = delete_stored_credential(&ai, &state_path, "cred-x", "P1").unwrap();
    assert!(
        matches!(&outcome, CredentialDeleteOutcome::StillReferenced { by } if by == &vec!["P2".to_string()]),
        "{outcome:?}"
    );
    // A requester that is neither referencer
    // is refused by both names — the check is
    // over references, not over the caller.
    let outcome = delete_stored_credential(&ai, &state_path, "cred-x", "P2").unwrap();
    assert!(
        matches!(&outcome, CredentialDeleteOutcome::StillReferenced { by } if by == &vec!["P1".to_string()]),
        "{outcome:?}"
    );
    std::fs::remove_dir_all(&dir).ok();

    // Only the requester references it: the
    // deletion goes through, and the store's
    // classes surface one by one.
    let dir = a6g_store_dir("delete-credential-solo");
    let ai = write(
        &dir,
        "ai.toml",
        "[[providers]]\nname = \"P1\"\nbase_url = \"https://api.example/v1\"\nauth = \"stored\"\ncredential = \"cred-x\"\nmodel = \"m\"\n\n[gevcard]\nstorage = \"file\"\n",
    );
    let state_path = write(&dir, "state.toml", "");
    let setup = setup_credential(&ai, PlaintextConsent::Approved, "cred-x", &envelope)
        .unwrap();
    assert!(
        matches!(setup, SetupOutcome::Complete { .. }),
        "the fixture setup completes, not merely returns: {setup:?}"
    );
    let outcome = delete_stored_credential(&ai, &state_path, "cred-x", "P1").unwrap();
    assert!(
        matches!(
            outcome,
            CredentialDeleteOutcome::Deleted(StoreDeleteOutcome::Deleted)
        ),
        "{outcome:?}"
    );
    let outcome = delete_stored_credential(&ai, &state_path, "cred-x", "P1").unwrap();
    assert!(
        matches!(
            outcome,
            CredentialDeleteOutcome::Deleted(StoreDeleteOutcome::AlreadyAbsent)
        ),
        "{outcome:?}"
    );
    std::fs::remove_dir_all(&dir).ok();

    // No policy, no pointer: no store is
    // installed, and the wrapper says so
    // instead of inventing a backend.
    let dir = test_dir("delete-credential-nostore");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = write(&dir, "state.toml", "");
    let outcome = delete_stored_credential(&ai, &state_path, "cred-x", "P1").unwrap();
    assert!(
        matches!(outcome, CredentialDeleteOutcome::NoStoreInstalled),
        "{outcome:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6g_delete_stored_credential_shadowed_definitions_still_protect() {
    // Jojo's A6g acceptance condition: the
    // reference scan runs over both homes'
    // RAW definition lists, so a credential
    // referenced only by a SHADOWED definition
    // is protected exactly like a live one —
    // deleting it would leave the shadowed
    // definition dangling the moment it is
    // promoted. Two shadow shapes: a state
    // fallback shadowed by a same-named file
    // provider, and a second same-named file
    // entry shadowed by the first.
    use crate::gevcard::{PlaintextConsent, SetupOutcome};
    let envelope = a6g_envelope();

    // Shape 1: the state's P2 (stored,
    // cred-x) is shadowed by the file's P2
    // (env auth, no credential). The
    // requester is the file's P1.
    let dir = a6g_store_dir("delete-credential-shadow-state");
    let ai = write(
        &dir,
        "ai.toml",
        "[[providers]]\nname = \"P1\"\nbase_url = \"https://api.example/v1\"\nauth = \"stored\"\ncredential = \"cred-x\"\nmodel = \"m\"\n\n[[providers]]\nname = \"P2\"\nbase_url = \"https://api.example/v1\"\napi_key_env = \"SOME_KEY\"\nmodel = \"m\"\n\n[gevcard]\nstorage = \"file\"\n",
    );
    let state_path = write(
        &dir,
        "state.toml",
        "[[ai_providers]]\nname = \"P2\"\nbase_url = \"https://api.example/v1\"\nauth = \"stored\"\ncredential = \"cred-x\"\nmodel = \"m\"\n",
    );
    let setup = setup_credential(&ai, PlaintextConsent::Approved, "cred-x", &envelope)
        .unwrap();
    assert!(
        matches!(setup, SetupOutcome::Complete { .. }),
        "the fixture setup completes: {setup:?}"
    );
    let outcome = delete_stored_credential(&ai, &state_path, "cred-x", "P1").unwrap();
    assert!(
        matches!(&outcome, CredentialDeleteOutcome::StillReferenced { by } if by == &vec!["P2".to_string()]),
        "the shadowed state fallback protects the credential: {outcome:?}"
    );
    let store = crate::gevcard::installed_store(&ai)
        .unwrap()
        .expect("the store is installed");
    assert!(
        store.get_credential("cred-x").is_ok(),
        "the credential survives the refused deletion"
    );
    std::fs::remove_dir_all(&dir).ok();

    // Shape 2: the file's second P2 entry
    // (stored, cred-x) is shadowed by its
    // first P2 entry (env auth).
    let dir = a6g_store_dir("delete-credential-shadow-file");
    let ai = write(
        &dir,
        "ai.toml",
        "[[providers]]\nname = \"P1\"\nbase_url = \"https://api.example/v1\"\nauth = \"stored\"\ncredential = \"cred-x\"\nmodel = \"m\"\n\n[[providers]]\nname = \"P2\"\nbase_url = \"https://api.example/v1\"\napi_key_env = \"SOME_KEY\"\nmodel = \"m\"\n\n[[providers]]\nname = \"P2\"\nbase_url = \"https://api.example/v1\"\nauth = \"stored\"\ncredential = \"cred-x\"\nmodel = \"m\"\n\n[gevcard]\nstorage = \"file\"\n",
    );
    let state_path = write(&dir, "state.toml", "");
    let setup = setup_credential(&ai, PlaintextConsent::Approved, "cred-x", &envelope)
        .unwrap();
    assert!(
        matches!(setup, SetupOutcome::Complete { .. }),
        "the fixture setup completes: {setup:?}"
    );
    let outcome = delete_stored_credential(&ai, &state_path, "cred-x", "P1").unwrap();
    assert!(
        matches!(&outcome, CredentialDeleteOutcome::StillReferenced { by } if by == &vec!["P2".to_string()]),
        "the shadowed file twin protects the credential: {outcome:?}"
    );
    let store = crate::gevcard::installed_store(&ai)
        .unwrap()
        .expect("the store is installed");
    assert!(
        store.get_credential("cred-x").is_ok(),
        "the credential survives the refused deletion"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_file_remove_cleanup_pending_then_retry_completes_it() {
    // §7 on the writer path: the definition
    // lands while the state lock is held, so
    // the cleanup reports Pending; the retry
    // (the definition now absent) completes
    // the cleanup — pick cleared, block set —
    // and reports already-applied with the
    // landed half.
    let dir = test_dir("remove-file-cleanup-retry");
    let ai_text = "[[providers]]\nname = \"Twin\"\nbase_url = \"https://file.test/v1\"\napi_key_env = \"TWIN_KEY\"\nmodel = \"m1\"\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = write(&dir, "state.toml", "ai_provider = \"Twin\"\n");
    let guard =
        persist::acquire_lock_guard(&state_path, Duration::from_secs(30)).unwrap();
    let outcome = remove_provider(&ai, &state_path, "Twin", None);
    assert!(
        matches!(
            outcome.definition,
            RemoveDefinition::Removed { home: Home::AiToml, .. }
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(outcome.selection, SelectionHalf::Pending);
    assert!(!outcome.pick_cleared);
    let state = load_state(&state_path);
    assert_eq!(
        state.ai.provider.as_deref(),
        Some("Twin"),
        "the cleanup has not landed yet"
    );
    drop(guard);
    let outcome = remove_provider(&ai, &state_path, "Twin", None);
    assert!(
        matches!(outcome.definition, RemoveDefinition::AlreadyApplied),
        "{:?}",
        outcome.definition
    );
    assert_eq!(
        outcome.selection,
        SelectionHalf::Landed {
            durability_uncertain: false
        }
    );
    assert!(outcome.pick_cleared, "the retry completed the cleanup");
    assert!(
        outcome.selection_blocked,
        "the block the first attempt owed is now recorded"
    );
    let state = load_state(&state_path);
    assert_eq!(state.ai.provider, None);
    assert_eq!(state.ai.blocked.len(), 1);
    assert_eq!(state.ai.blocked[0].name, "Twin");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_state_remove_selector_pending_then_retry_completes_it() {
    // The state-home removal's selector phase
    // is a separate span transaction: with
    // ai.toml's lock held it reports Pending
    // (the definition half stands), and the
    // retry completes the clearing.
    let dir = test_dir("remove-state-selector-retry");
    let ai_text = "provider = \"Beta\"\n\n[[providers]]\nname = \"FileOne\"\nbase_url = \"https://one.test/v1\"\napi_key_env = \"ONE_KEY\"\nmodel = \"m1\"\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = write(
        &dir,
        "state.toml",
        &fallback_block("Beta", "https://beta.test/v1"),
    );
    let guard = persist::acquire_lock_guard(&ai, Duration::from_secs(30)).unwrap();
    let outcome = remove_provider(&ai, &state_path, "Beta", None);
    assert!(
        matches!(
            outcome.definition,
            RemoveDefinition::Removed { home: Home::State, .. }
        ),
        "{:?}",
        outcome.definition
    );
    assert_eq!(outcome.selection, SelectionHalf::Pending);
    assert!(!outcome.selector_cleared);
    assert!(
        std::fs::read_to_string(&ai).unwrap().contains("provider = \"Beta\""),
        "the selector still names Beta"
    );
    drop(guard);
    let outcome = remove_provider(&ai, &state_path, "Beta", None);
    assert!(
        matches!(outcome.definition, RemoveDefinition::AlreadyApplied),
        "{:?}",
        outcome.definition
    );
    assert!(outcome.selector_cleared, "the retry completed the clearing");
    assert_eq!(
        outcome.selection,
        SelectionHalf::Landed {
            durability_uncertain: false
        }
    );
    assert_eq!(AiProviders::load_from(&ai).preferred, None);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_state_remove_does_not_clear_a_selector_pointing_at_a_shadowing_file_entry() {
    // The removed state entry was shadowed by
    // a file entry of the same name: the
    // removal changed nothing effective, and
    // the selector — which resolves to the
    // file entry, still standing — is not
    // the removal's to clear.
    let dir = test_dir("remove-state-selector-shadowed");
    let ai_text = "provider = \"Twin\"\n\n[[providers]]\nname = \"Twin\"\nbase_url = \"https://file.test/v1\"\napi_key_env = \"TWIN_KEY\"\nmodel = \"m1\"\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = write(
        &dir,
        "state.toml",
        &fallback_block("Twin", "https://state.test/v1"),
    );
    let outcome = remove_provider(&ai, &state_path, "Twin", Some(Home::State));
    assert!(matches!(
        outcome.definition,
        RemoveDefinition::Removed { home: Home::State, .. }
    ));
    assert_eq!(outcome.aftermath, Some(EffectiveAftermath::NoEffectiveChange));
    assert!(!outcome.selector_cleared);
    assert!(!outcome.selection_blocked);
    assert_eq!(
        AiProviders::load_from(&ai).preferred.as_deref(),
        Some("Twin"),
        "the selector still names the standing file entry"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_remove_of_an_unprovable_file_entry_is_unmanaged_and_cleans_nothing() {
    let dir = test_dir("remove-file-unmanaged");
    let ai_text = "[[providers]]\n\"name\" = \"Quoted\"\nbase_url = \"https://q.test/v1\"\nmodel = \"qm\"\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = write(&dir, "state.toml", "ai_provider = \"Quoted\"\n");
    let outcome = remove_provider(&ai, &state_path, "Quoted", None);
    match &outcome.definition {
        RemoveDefinition::Unmanaged { home, reason } => {
            assert_eq!(*home, Home::AiToml);
            assert!(reason.contains("name"), "{reason}");
        }
        other => panic!("expected Unmanaged, got {other:?}"),
    }
    assert_eq!(outcome.selection, SelectionHalf::NotAttempted);
    assert_eq!(std::fs::read_to_string(&ai).unwrap(), ai_text);
    let state = load_state(&state_path);
    assert_eq!(
        state.ai.provider.as_deref(),
        Some("Quoted"),
        "no cleanup ran — the provider still exists"
    );
    assert!(state.ai.blocked.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_add_activation_lifts_a_recorded_block() {
    // The explicit-selection lift: after a
    // removal blocks the default stand-in, an
    // add (whose activation is an explicit
    // selection landing) clears the block.
    let dir = test_dir("remove-block-add-lifts");
    let ai_text = "[[providers]]\nname = \"Only\"\nbase_url = \"https://only.test/v1\"\napi_key_env = \"ONLY_KEY\"\nmodel = \"m1\"\n";
    let ai = write(&dir, "ai.toml", ai_text);
    let state_path = write(&dir, "state.toml", "ai_provider = \"Only\"\n");
    let outcome = remove_provider(&ai, &state_path, "Only", None);
    assert!(outcome.selection_blocked);
    assert_eq!(load_state(&state_path).ai.blocked.len(), 1);
    let outcome = add_provider(&ai, &state_path, &provider("NewOne", "https://new.test/v1"));
    assert!(matches!(
        outcome.definition,
        AddDefinition::Appended { .. }
    ));
    let state = load_state(&state_path);
    assert!(
        state.ai.blocked.is_empty(),
        "the activation lifted every recorded block"
    );
    assert_eq!(state.ai.provider.as_deref(), Some("NewOne"));
    let cfg = send_path_cfg(&ai, &state_path, Some("NewOne"));
    assert!(cfg.selection_block.is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_remove_absent_and_wrong_home_addressing() {
    let dir = test_dir("remove-absent");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_path = dir.join("state.toml");
    // Nowhere: the goal state holds.
    let outcome = remove_provider(&ai, &state_path, "Ghost", None);
    assert!(
        matches!(outcome.definition, RemoveDefinition::AlreadyApplied),
        "{:?}",
        outcome.definition
    );
    // Addressed at the state home, defined
    // only in the file: NotFound, naming
    // where it does live.
    let outcome = remove_provider(&ai, &state_path, "Existing", Some(Home::State));
    assert!(
        matches!(
            outcome.definition,
            RemoveDefinition::NotFound {
                present_in: Some(Home::AiToml)
            }
        ),
        "{:?}",
        outcome.definition
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ---- Cross-process concurrency (safeguard 2) ----
//
// The suite's established pattern (see the
// client/persist child tests): the test
// binary re-invokes itself with `--exact`,
// the child branch performs one role and
// records its outcome tag in the shared
// directory, and the parent asserts on the
// pair of tags and the final files. The
// assertions are chosen to hold under EVERY
// interleaving — that is what makes them
// pins of the guarantee rather than of a
// schedule. Coordination is by rendezvous
// files, never by timing.

const CHILD_ENV: &str = "GEV_MANAGE_CHILD";
const CHILD_DIR_ENV: &str = "GEV_MANAGE_CHILD_DIR";
const RACE_ADD_FILE: &str = "manage::tests::a6f2_race_adds_in_ai_toml_exactly_one_lands";
const RACE_ADD_STATE: &str = "manage::tests::a6f2_race_adds_in_state_exactly_one_lands";
const RACE_RENAME: &str = "manage::tests::a6f2_race_renames_to_one_name_exactly_one_lands";
const RACE_CRED: &str = "manage::tests::a6f2_race_disjoint_credential_edits_both_land";
const RACE_MIXED: &str =
    "manage::tests::a6f3_race_mixed_home_add_and_rename_exactly_one_lands";

fn add_outcome_tag(outcome: &AddOutcome) -> &'static str {
    match &outcome.definition {
        AddDefinition::Appended { .. } => "appended",
        AddDefinition::StoredInState { .. } => "stored",
        AddDefinition::AlreadyCommitted => "already",
        AddDefinition::Rejected(ValidationFailure::DuplicateName { .. }) => "duplicate",
        AddDefinition::Rejected(_) => "rejected",
        AddDefinition::Failed(_) => "failed",
    }
}

fn edit_outcome_tag(outcome: &EditOutcome) -> &'static str {
    match &outcome.definition {
        EditDefinition::Edited { .. } => "edited",
        EditDefinition::AlreadyApplied { .. } => "already",
        EditDefinition::Rejected(ValidationFailure::DuplicateName { .. }) => "duplicate",
        EditDefinition::Rejected(_) => "rejected",
        EditDefinition::Unmanaged { .. } => "unmanaged",
        EditDefinition::NotFound => "not-found",
        EditDefinition::Failed(_) => "failed",
    }
}

fn rendezvous(dir: &Path, role: &str) {
    std::fs::write(dir.join(format!("ready-{role}")), b"").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !(dir.join("ready-a").exists() && dir.join("ready-b").exists()) {
        assert!(
            std::time::Instant::now() < deadline,
            "rendezvous timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What a `GEV_MANAGE_CHILD` marker means for
/// the test asking: not a child at all, or a
/// child with this role. A marker that is
/// present but malformed, or that names a
/// different test, is a hard failure — never a
/// fall-through to parent behavior. (The
/// fall-through is what let misrecognized
/// children spawn children of their own,
/// recursively, in the original draft.)
enum ChildSpec {
    NotAChild,
    Child(String),
}

fn child_spec_for(spec: Option<&str>, test: &str) -> ChildSpec {
    let Some(spec) = spec else {
        return ChildSpec::NotAChild;
    };
    let Some((want_test, role)) = spec.rsplit_once(':') else {
        panic!(
            "{CHILD_ENV} is set but malformed: expected \
                 '<test-path>:<role>', got {spec:?}"
        );
    };
    if role != "a" && role != "b" {
        panic!(
            "{CHILD_ENV} is set but malformed: role must be \
                 'a' or 'b', got {role:?}"
        );
    }
    if want_test != test {
        panic!(
            "{CHILD_ENV} names {want_test:?} but this test is \
                 {test:?}; refusing to fall through to parent behavior"
        );
    }
    ChildSpec::Child(role.to_string())
}

/// The child branch: when this process was
/// spawned as a race child for `test`,
/// perform the role, record its outcome tag,
/// and report `true` (the calling test then
/// returns, passing trivially).
fn child_main(test: &str) -> bool {
    let ChildSpec::Child(role) =
        child_spec_for(std::env::var(CHILD_ENV).ok().as_deref(), test)
    else {
        return false;
    };
    let role = role.as_str();
    let dir = PathBuf::from(std::env::var(CHILD_DIR_ENV).unwrap());
    let ai = dir.join("ai.toml");
    let state_path = dir.join("state.toml");
    let tag = match test {
        RACE_ADD_FILE | RACE_ADD_STATE => {
            let url = if role == "a" {
                "https://a.test/v1"
            } else {
                "https://b.test/v1"
            };
            add_outcome_tag(&add_provider(&ai, &state_path, &provider("Racer", url)))
        }
        RACE_RENAME => {
            let from = if role == "a" { "Alpha" } else { "Beta" };
            let edit = ProviderEdit {
                new_name: Some("Same".to_string()),
                ..ProviderEdit::default()
            };
            edit_outcome_tag(&edit_provider(&ai, &state_path, from, None, &edit, None))
        }
        RACE_MIXED => {
            rendezvous(&dir, role);
            if role == "a" {
                // The ai.toml home: an append
                // through the gate.
                add_outcome_tag(&add_provider(
                    &ai,
                    &state_path,
                    &provider("Racer", "https://a.test/v1"),
                ))
            } else {
                // The state home: a rename of
                // the state provider "Beta" to
                // the same name.
                let edit = ProviderEdit {
                    new_name: Some("Racer".to_string()),
                    ..ProviderEdit::default()
                };
                edit_outcome_tag(&edit_provider(&ai, &state_path, "Beta", None, &edit, None))
            }
        }
        RACE_CRED => {
            rendezvous(&dir, role);
            let (name, cred) = if role == "a" {
                ("P1", "c1-new")
            } else {
                ("P2", "c2-new")
            };
            let edit = ProviderEdit {
                credential: Some(cred.to_string()),
                ..ProviderEdit::default()
            };
            edit_outcome_tag(&edit_provider(&ai, &state_path, name, None, &edit, None))
        }
        _ => "unknown-test",
    };
    std::fs::write(dir.join(format!("outcome-{role}.txt")), tag).unwrap();
    true
}

fn spawn_child(test: &str, role: &str, dir: &Path) -> std::process::Child {
    let stdout = std::fs::File::create(dir.join(format!("child-{role}.out"))).unwrap();
    let stderr = std::fs::File::create(dir.join(format!("child-{role}.err"))).unwrap();
    std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--test-threads=1", "--nocapture"])
        .env(CHILD_ENV, format!("{test}:{role}"))
        .env(CHILD_DIR_ENV, dir)
        .stdout(std::process::Stdio::from(stdout))
        .stderr(std::process::Stdio::from(stderr))
        .spawn()
        .unwrap()
}

fn wait_child(mut child: std::process::Child, dir: &Path, role: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    loop {
        match child.try_wait().unwrap() {
            Some(status) => {
                assert!(
                    status.success(),
                    "race child {role} failed; stderr:\n{}",
                    std::fs::read_to_string(dir.join(format!("child-{role}.err")))
                        .unwrap_or_default()
                );
                return;
            }
            None => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "race child {role} timed out"
                );
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

fn outcome_of(dir: &Path, role: &str) -> String {
    std::fs::read_to_string(dir.join(format!("outcome-{role}.txt"))).unwrap()
}

fn race_pair(test: &str, dir: &Path) -> (String, String) {
    let a = spawn_child(test, "a", dir);
    let b = spawn_child(test, "b", dir);
    wait_child(a, dir, "a");
    wait_child(b, dir, "b");
    (outcome_of(dir, "a"), outcome_of(dir, "b"))
}

#[test]
fn a6f2_child_spec_absent_marker_is_not_a_child() {
    assert!(matches!(
        child_spec_for(None, RACE_ADD_FILE),
        ChildSpec::NotAChild
    ));
}

#[test]
fn a6f2_child_spec_matching_marker_yields_the_role() {
    let spec = format!("{RACE_ADD_FILE}:b");
    assert!(matches!(
        child_spec_for(Some(&spec), RACE_ADD_FILE),
        ChildSpec::Child(ref role) if role == "b"
    ));
}

#[test]
#[should_panic(expected = "malformed")]
fn a6f2_child_spec_without_a_role_is_a_hard_failure() {
    let _ = child_spec_for(Some(RACE_ADD_FILE), RACE_ADD_FILE);
}

#[test]
#[should_panic(expected = "malformed")]
fn a6f2_child_spec_with_an_unknown_role_is_a_hard_failure() {
    let spec = format!("{RACE_ADD_FILE}:c");
    let _ = child_spec_for(Some(&spec), RACE_ADD_FILE);
}

#[test]
#[should_panic(expected = "refusing to fall through to parent behavior")]
fn a6f2_child_spec_naming_another_test_is_a_hard_failure() {
    let spec = format!("{RACE_ADD_STATE}:a");
    let _ = child_spec_for(Some(&spec), RACE_ADD_FILE);
}

#[test]
fn a6f2_race_adds_in_ai_toml_exactly_one_lands() {
    if child_main(RACE_ADD_FILE) {
        return;
    }
    let dir = test_dir("race-add-file");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    let (a, b) = race_pair(RACE_ADD_FILE, &dir);
    let mut tags = [a.as_str(), b.as_str()];
    tags.sort();
    assert_eq!(
        tags,
        ["appended", "duplicate"],
        "in-lock validation serializes the race: one lands, one is refused"
    );
    let text = std::fs::read_to_string(&ai).unwrap();
    assert_eq!(text.matches("name = \"Racer\"").count(), 1);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_race_adds_in_state_exactly_one_lands() {
    if child_main(RACE_ADD_STATE) {
        return;
    }
    let dir = test_dir("race-add-state");
    write(&dir, "ai.toml", "[hand]\nx = 1\n");
    let (a, b) = race_pair(RACE_ADD_STATE, &dir);
    let mut tags = [a.as_str(), b.as_str()];
    tags.sort();
    assert_eq!(tags, ["duplicate", "stored"]);
    let state = load_state(&dir.join("state.toml"));
    assert_eq!(
        state
            .ai
            .providers
            .iter()
            .filter(|p| p.name == "Racer")
            .count(),
        1
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_race_renames_to_one_name_exactly_one_lands() {
    if child_main(RACE_RENAME) {
        return;
    }
    let dir = test_dir("race-rename");
    write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_text = format!(
        "{}{}",
        fallback_block("Alpha", "https://a.test/v1"),
        fallback_block("Beta", "https://b.test/v1")
    );
    write(&dir, "state.toml", &state_text);
    let (a, b) = race_pair(RACE_RENAME, &dir);
    let mut tags = [a.as_str(), b.as_str()];
    tags.sort();
    assert_eq!(
        tags,
        ["duplicate", "edited"],
        "the state transaction serializes the renames: the second validation sees the first's new name"
    );
    let state = load_state(&dir.join("state.toml"));
    let names: Vec<&str> = state
        .ai
        .providers
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(
        names.iter().filter(|n| **n == "Same").count(),
        1,
        "exactly one provider took the target name: {names:?}"
    );
    assert_eq!(names.len(), 2, "the loser kept its own name");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f2_race_disjoint_credential_edits_both_land() {
    if child_main(RACE_CRED) {
        return;
    }
    let dir = test_dir("race-cred");
    write(&dir, "ai.toml", ELIGIBLE_AI);
    let state_text = format!(
        "{}{}",
        stored_fallback_block("P1", "https://p1.test/v1", "c1"),
        stored_fallback_block("P2", "https://p2.test/v1", "c2")
    );
    write(&dir, "state.toml", &state_text);
    let (a, b) = race_pair(RACE_CRED, &dir);
    assert_eq!((a.as_str(), b.as_str()), ("edited", "edited"));
    let state = load_state(&dir.join("state.toml"));
    let cred_of = |n: &str| {
        state
            .ai
            .providers
            .iter()
            .find(|p| p.name == n)
            .unwrap()
            .credential
            .clone()
    };
    assert_eq!(cred_of("P1"), "c1-new", "no lost update on P1");
    assert_eq!(cred_of("P2"), "c2-new", "no lost update on P2");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a6f3_race_mixed_home_add_and_rename_exactly_one_lands() {
    if child_main(RACE_MIXED) {
        return;
    }
    // The A6f-2 cross-home window's own shape:
    // one child creates the name "Racer" in
    // ai.toml (the append path), the other
    // creates it in state.toml (a rename of
    // "Beta"). Before the management lock,
    // both validations could pass — each read
    // the other home before the other's
    // commit landed. Under the lock the
    // operations serialize: exactly one
    // lands, the other is refused as a
    // duplicate, under every interleaving.
    let dir = test_dir("race-mixed");
    let ai = write(&dir, "ai.toml", ELIGIBLE_AI);
    write(
        &dir,
        "state.toml",
        &fallback_block("Beta", "https://beta.test/v1"),
    );
    let (a, b) = race_pair(RACE_MIXED, &dir);
    assert!(
        (a == "appended" && b == "duplicate") || (a == "duplicate" && b == "edited"),
        "exactly one creation lands across homes: add={a}, rename={b}"
    );
    let file = AiProviders::load_from(&ai);
    let state = load_state(&dir.join("state.toml"));
    let in_file = file.list.iter().filter(|p| p.name == "Racer").count();
    let in_state = state
        .ai
        .providers
        .iter()
        .filter(|p| p.name == "Racer")
        .count();
    assert_eq!(
        in_file + in_state,
        1,
        "exactly one definition named Racer exists across both homes"
    );
    std::fs::remove_dir_all(&dir).ok();
}

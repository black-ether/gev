use std::path::Path;

use crate::client::{self, AiProviders, AuthMethod};
use crate::aistate;

use super::{acquire_management_lock, ManageFailure};

// ---- credential-id generation (A6g completion) ----

/// The slug a generated credential id is built
/// from: the provider name lowercased, runs of
/// non-alphanumeric characters folded to one `-`,
/// leading/trailing `-` trimmed. An empty result
/// (a name with no alphanumeric characters at all)
/// falls back to `provider`, so the id is never
/// empty — the store's one requirement.
fn credential_id_slug(provider_name: &str) -> String {
    let mut slug = String::new();
    let mut pending_dash = false;
    for c in provider_name.chars() {
        if c.is_alphanumeric() {
            if pending_dash && !slug.is_empty() {
                slug.push('-');
            }
            pending_dash = false;
            slug.extend(c.to_lowercase());
        } else {
            pending_dash = true;
        }
    }
    if slug.is_empty() {
        "provider".to_string()
    } else {
        slug
    }
}

/// Generate a credential identifier for a provider
/// that is switching to (or being created with)
/// stored authentication (A6g completion): the id
/// is INTERNAL — the user never types, sees as a
/// form field, or manages it — so it is minted
/// here, in the management layer, by one rule.
/// The first candidate is `<slug>-main`; on a
/// collision with ANY existing definition's
/// credential the suffix advances `-2`, `-3`, …
/// The collision check reads the un-deduped view
/// of `ai.toml` (`all_definitions_from_toml_str`,
/// so a shadowed twin's reference counts) plus
/// the `state.toml` fallback list — every home a
/// definition can live in. Read-only: nothing is
/// written, and no lock is taken (the caller's
/// add/edit operation runs under the management
/// lock immediately after; a same-id race would
/// need two gev processes creating same-named
/// providers in the same instant, and the store
/// itself treats a re-put under one id as a
/// replacement, never a cross-provider leak —
/// the envelope's origin binding still governs
/// where the key may be sent).
pub fn generate_credential_id(ai_path: &Path, state_path: &Path, provider_name: &str) -> String {
    let mut taken: Vec<String> = Vec::new();
    if let Ok(text) = std::fs::read_to_string(ai_path) {
        for p in client::AiProviders::all_definitions_from_toml_str(&text) {
            if !p.credential.is_empty() {
                taken.push(p.credential);
            }
        }
    }
    for p in &crate::aistate::load_from_path(state_path).providers {
        if !p.credential.is_empty() {
            taken.push(p.credential.clone());
        }
    }
    let slug = credential_id_slug(provider_name);
    let first = format!("{slug}-main");
    if !taken.iter().any(|t| t == &first) {
        return first;
    }
    for n in 2.. {
        let candidate = format!("{slug}-main-{n}");
        if !taken.iter().any(|t| t == &candidate) {
            return candidate;
        }
    }
    unreachable!("the suffix space is unbounded")
}

// ---- credential operations (A6g step 3) ----

/// The outcome of [`delete_stored_credential`].
#[derive(Debug)]
pub enum CredentialDeleteOutcome {
    /// The store answered the deletion; its own
    /// outcome class rides along (deleted,
    /// already absent, or deleted-but-unconfirmed
    /// — reported as the store reported it, never
    /// rounded up to a cleaner story).
    Deleted(client::StoreDeleteOutcome),
    /// A provider OTHER than the requester still
    /// references this credential; deleting it
    /// would break them, so nothing was deleted.
    /// The referencing names are listed.
    StillReferenced { by: Vec<String> },
    /// The persisted policy selects no store
    /// (unresolved `auto`, no pointer): no
    /// credential can live anywhere, so there is
    /// nothing to delete.
    NoStoreInstalled,
    /// The policy could not be read, or the
    /// store itself failed; the failure's own
    /// wording rides along.
    StoreFailed(String),
}

/// Store a credential through the E3 setup flow,
/// under the management lock (A6g step 3,
/// carried requirement 3): the panel's
/// credential creation goes through here so it
/// participates in the management concurrency
/// policy instead of racing provider operations.
/// The backends offered to the flow are the ones
/// the resolver itself would use (the keyring
/// store, and the file store beside `ai.toml` —
/// the `installed_store` construction), and the
/// plaintext consent is the caller's explicit
/// input, exactly as the E3 contract requires:
/// this wrapper neither manufactures nor infers
/// it.
pub fn setup_credential(
    ai_path: &Path,
    consent: crate::gevcard::PlaintextConsent,
    credential: &str,
    envelope: &client::CredentialEnvelope,
) -> Result<crate::gevcard::SetupOutcome, ManageFailure> {
    use crate::gevcard::{
        FileCredentialStore, KeyringCandidate, SetupStores,
    };
    let _lock = acquire_management_lock(ai_path)?;
    let keyring = crate::gevcard::KeyringCredentialStore::for_ai_path(ai_path);
    let persistence = keyring.persistence();
    let dir = ai_path.parent().unwrap_or_else(|| Path::new(""));
    let file = FileCredentialStore::new(dir.join("gevcard.toml"));
    let stores = SetupStores {
        keyring: Some(KeyringCandidate {
            store: &keyring,
            persistence,
        }),
        file: Some(&file),
    };
    Ok(crate::gevcard::setup_store_credential(
        ai_path, &stores, consent, credential, envelope,
    ))
}

/// Delete a stored credential through the
/// policy-selected store, under the management
/// lock (A6g step 3, carried requirement 3). The
/// reference check runs INSIDE the lock, over
/// both homes' current definitions — including
/// SHADOWED definitions (a later `[[providers]]`
/// entry the parser's first-wins dedup keeps out
/// of the effective list, and state fallbacks a
/// file provider shadows): deleting a credential
/// any of them references would leave it dangling
/// the moment it is promoted, so a shadowed
/// reference protects the credential exactly
/// like a live one (A6g follow-up: the scan reads
/// the file's un-deduped definitions view as well
/// as the effective list). A credential another
/// provider (besides `requesting_provider`)
/// still references is never deleted under it —
/// the concurrent-deletion protocol the A6 plan
/// records (a removal reports a credential
/// orphaned or still-referenced; it is this
/// explicit operation, and only it, that
/// deletes). The requester's own reference does
/// not block the deletion: removing the
/// credential one's own provider uses is the
/// operation's purpose, and its consequence
/// (that provider then has no key) is the
/// caller's to surface.
pub fn delete_stored_credential(
    ai_path: &Path,
    state_path: &Path,
    credential: &str,
    requesting_provider: &str,
) -> Result<CredentialDeleteOutcome, ManageFailure> {
    let _lock = acquire_management_lock(ai_path)?;
    let file = AiProviders::load_from(ai_path);
    let file_text = std::fs::read_to_string(ai_path).unwrap_or_default();
    let all_definitions = AiProviders::all_definitions_from_toml_str(&file_text);
    let state = aistate::load_from_path(state_path);
    let mut by: Vec<String> = Vec::new();
    for p in file.list.iter().chain(all_definitions.iter()) {
        if p.auth == AuthMethod::Stored
            && p.credential == credential
            && p.name != requesting_provider
            && !by.contains(&p.name)
        {
            by.push(p.name.clone());
        }
    }
    for p in &state.providers {
        if p.auth == AuthMethod::Stored
            && p.credential == credential
            && p.name != requesting_provider
        {
            by.push(p.name.clone());
        }
    }
    if !by.is_empty() {
        return Ok(CredentialDeleteOutcome::StillReferenced { by });
    }
    let store = match crate::gevcard::installed_store(ai_path) {
        Ok(Some(store)) => store,
        Ok(None) => return Ok(CredentialDeleteOutcome::NoStoreInstalled),
        Err(e) => return Ok(CredentialDeleteOutcome::StoreFailed(e.to_string())),
    };
    match store.delete_credential(credential) {
        Ok(outcome) => Ok(CredentialDeleteOutcome::Deleted(outcome)),
        Err(e) => Ok(CredentialDeleteOutcome::StoreFailed(e.to_string())),
    }
}

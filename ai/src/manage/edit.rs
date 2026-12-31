use std::path::{Path, PathBuf};

use crate::client::{
    self, AiProviders, AppendFailure, AuthMethod, CredentialError, CredentialStore, Provider,
};
use crate::persist::{self, PersistError, TransactOpts, VerifiedOutcome};
use crate::spanwrite::{self, SelectorVerdict, SpanVerdict};
use crate::aistate::{self, AddedProvider, AiStateOp, BlockedSelection, StateTxError};

use super::add::StateRefusal;
use super::selection::{clear_block_in_state, migrate_selector, rename_selection_in_state};
use super::{
    acquire_management_lock, added_from_provider, combine_selection, name_conflict,
    provider_from_added, Home, ManageFailure, SelectionHalf, ValidationFailure, STRICT_DEADLINE,
};

// ---- edit_provider ----

/// One edit to a provider definition: each
/// field `None` leaves the definition's field
/// unchanged. The edit applies to the whole
/// definition — the resulting entry is computed
/// and validated as a unit (A6d's discipline:
/// the authentication shape is interpreted from
/// the *resulting* fields, never patched
/// field-by-field around a check).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderEdit {
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub api_key_env: Option<String>,
    /// The `auth` value as it would be written
    /// in a definition file (`"env"`, `"stored"`,
    /// `"none"`, or blank/absent for the legacy
    /// derivation). Interpreted by
    /// `interpret_auth` inside the transaction,
    /// exactly as a file entry's value is — an
    /// unrecognized value is a validation
    /// refusal, never a silent derivation.
    pub auth: Option<String>,
    /// The credential reference (an identifier,
    /// never a key value).
    pub credential: Option<String>,
    /// Rename the provider to this name, with
    /// the selection migration (pick and model
    /// overrides follow the new name) the brief
    /// mandates (OD-3).
    pub new_name: Option<String>,
}

/// The definition half of an [`edit_provider`]
/// outcome.
#[derive(Debug)]
pub enum EditDefinition {
    /// The edit landed in the named home.
    Edited {
        home: Home,
        durability_uncertain: bool,
    },
    /// The definition already holds exactly the
    /// edit's post-state (a re-attempt after a
    /// committed-but-unconfirmed write, resolved
    /// by parsed-state comparison): nothing was
    /// written again.
    AlreadyApplied { home: Home },
    /// The definition lives in `ai.toml` but its
    /// span is not provable by the span writer
    /// (A6f-3): the file or the entry is outside
    /// the writer's provable boundary, and the
    /// reason says why. Nothing was written; the
    /// host points the user at the file to edit
    /// by hand.
    Unmanaged { home: Home, reason: String },
    /// No definition with the addressed name
    /// exists in the addressed home.
    NotFound,
    /// Validation refused the edit.
    Rejected(ValidationFailure),
    /// The write itself failed.
    Failed(ManageFailure),
}

/// Facts an edit's outcome carries beside its
/// halves — consequences a host must be able to
/// show, which are not failures.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditFacts {
    /// The edit changed the endpoint of a
    /// `stored` provider. The stored credential
    /// stays bound to the OLD origin (A6e-E4):
    /// resolution will refuse with an origin
    /// mismatch until the credential is
    /// re-stored against the new endpoint. The
    /// edit persists; A6f does not re-bind.
    pub origin_rebind_required: bool,
    /// The edit changed the credential
    /// reference, a store was supplied, and the
    /// store answered: whether the new reference
    /// resolves to a stored credential. `None`
    /// when the reference did not change, no
    /// store was supplied, or the store could
    /// not answer (unavailable/denied — an
    /// unknown, not a `false`).
    pub credential_resolves: Option<bool>,
    /// The edited definition is shadowed by a
    /// same-named definition in the other home:
    /// the edit is real in its home, but the
    /// effective provider under that name is the
    /// other home's, unchanged.
    pub shadowed: bool,
    /// A rename migrated the `ai.toml` top-level
    /// selector (`provider = "..."`) from the old
    /// name to the new one (A6f-3, carried
    /// requirement 3): the selector named the
    /// renamed provider when the operation began
    /// and names the new name now. The write
    /// itself is reported in the outcome's
    /// selection half; this fact records that the
    /// migration was this operation's to make.
    pub selector_migrated: bool,
}

/// The outcome of [`edit_provider`].
#[derive(Debug)]
pub struct EditOutcome {
    pub definition: EditDefinition,
    /// The migration half: for a rename, what
    /// happened to the pick and the model
    /// overrides (they ride the definition's own
    /// transaction in the state home, so a
    /// landed rename reports them landed with
    /// it). `NotApplicable` for a non-rename
    /// edit.
    pub selection: SelectionHalf,
    pub facts: EditFacts,
    /// A malformed state file was found during
    /// the operation and backed up to this path
    /// before the write proceeded from empty.
    pub state_backup: Option<PathBuf>,
}

/// Resolve which home an operation addresses:
/// the caller's explicit home when given, else
/// the home of the effective definition under
/// `name` (the file wins an exact-name clash),
/// else — for a rename edit — the home of the
/// rename's target name (a re-attempt addressed
/// at the old name finds the landed rename
/// there). `None` when the name is defined
/// nowhere.
fn target_home(
    file: &AiProviders,
    fallbacks: &[AddedProvider],
    name: &str,
    new_name: Option<&str>,
    explicit: Option<Home>,
) -> Option<Home> {
    if let Some(home) = explicit {
        return Some(home);
    }
    let home_of = |n: &str| {
        if file.list.iter().any(|p| p.name == n) {
            Some(Home::AiToml)
        } else if fallbacks.iter().any(|p| p.name == n) {
            Some(Home::State)
        } else {
            None
        }
    };
    home_of(name).or_else(|| new_name.and_then(home_of))
}

/// Apply an edit to a definition and validate
/// the result (inside the caller's transaction):
/// the authentication shape is interpreted from
/// the resulting fields by the one
/// implementation, so a method change to
/// `stored` without a credential reference and
/// an invalid method value refuse exactly as
/// they do at parse time.
fn apply_edit(
    current: &AddedProvider,
    edit: &ProviderEdit,
) -> Result<AddedProvider, ValidationFailure> {
    let mut next = current.clone();
    if let Some(value) = &edit.base_url {
        next.base_url = value.trim().trim_end_matches('/').to_string();
    }
    if let Some(value) = &edit.model {
        next.model = value.trim().to_string();
    }
    if let Some(value) = &edit.api_key_env {
        next.api_key_env = value.trim().to_string();
    }
    if let Some(value) = &edit.credential {
        next.credential = value.trim().to_string();
    }
    if let Some(raw) = &edit.auth {
        let (method, credential) = client::interpret_auth(
            Some(raw),
            &next.api_key_env,
            Some(next.credential.as_str()),
        )
        .map_err(ValidationFailure::InvalidAuth)?;
        next.auth = method;
        next.credential = credential;
    } else if next.auth == AuthMethod::Stored && next.credential.is_empty() {
        // The method is unchanged, but a field
        // edit emptied the reference `stored`
        // stands on.
        return Err(ValidationFailure::StoredWithoutCredential);
    }
    if next.base_url.is_empty() {
        return Err(ValidationFailure::EmptyBaseUrl);
    }
    if let Some(new_name) = &edit.new_name {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(ValidationFailure::EmptyName);
        }
        next.name = trimmed.to_string();
    }
    Ok(next)
}

/// Whether `existing` already holds every field
/// an edit asks for (the landed-rename
/// comparison): each field the edit sets matches
/// the entry's, under the same interpretation
/// the edit itself applies.
fn edit_already_reflected(existing: &AddedProvider, edit: &ProviderEdit) -> bool {
    if let Some(value) = &edit.base_url {
        if existing.base_url != value.trim().trim_end_matches('/') {
            return false;
        }
    }
    if let Some(value) = &edit.model {
        if existing.model != value.trim() {
            return false;
        }
    }
    if let Some(value) = &edit.api_key_env {
        if existing.api_key_env != value.trim() {
            return false;
        }
    }
    if let Some(value) = &edit.credential {
        if existing.credential != value.trim() {
            return false;
        }
    }
    if let Some(raw) = &edit.auth {
        match client::interpret_auth(
            Some(raw),
            &existing.api_key_env,
            Some(existing.credential.as_str()),
        ) {
            Ok((method, _)) if method == existing.auth => {}
            _ => return false,
        }
    }
    true
}

/// What a state-home edit's computation
/// decided, carried out beside the commit.
enum EditValue {
    Edited,
    AlreadyApplied,
}

/// Edit a provider definition in place: the
/// named fields change, the rest of the
/// definition — including fields this version
/// does not know — is the file's own business
/// (the state renderer's unknown-key
/// preservation is untouched by this layer).
///
/// Both homes are fully operational (A6f-3):
/// the state home edits through its transaction
/// renderer; the `ai.toml` home edits through
/// the span writer (`ai_engine::spanwrite`)
/// inside a verified span transaction, and a
/// definition whose span is not provable
/// resolves as [`EditDefinition::Unmanaged`] —
/// nothing written, the host points at the file.
/// Rename (the edit's `new_name`) migrates the
/// selection: the state-side pick and model
/// overrides follow the new name (in the
/// definition's own transaction in the state
/// home; in a separate preference-class
/// transaction for a file-home rename), and the
/// `ai.toml` top-level selector migrates too
/// when it names the renamed provider (carried
/// requirement 3) — riding the definition
/// transaction for a file-home rename, as a
/// selection-phase span transaction for a
/// state-home rename — reported in the selection
/// half and in [`EditFacts::selector_migrated`].
///
/// `store`, when supplied, is consulted *after*
/// the edit lands for one fact only: whether a
/// changed credential reference resolves
/// ([`EditFacts::credential_resolves`]). It is
/// never consulted inside the transaction, nor
/// while the management lock is held (a store
/// may prompt; no lock is held across a
/// prompt), and no key value is ever read into
/// an outcome.
///
/// The operation itself runs under the
/// management lock (A6f-3, see the module doc):
/// contention on it is a typed failure with
/// nothing written.
pub fn edit_provider(
    ai_path: &Path,
    state_path: &Path,
    name: &str,
    home: Option<Home>,
    edit: &ProviderEdit,
    store: Option<&dyn CredentialStore>,
) -> EditOutcome {
    let lock = match acquire_management_lock(ai_path) {
        Ok(lock) => lock,
        Err(failure) => {
            return EditOutcome {
                definition: EditDefinition::Failed(failure),
                selection: SelectionHalf::NotAttempted,
                facts: EditFacts::default(),
                state_backup: None,
            };
        }
    };
    let (mut outcome, credential_change) =
        edit_provider_locked(ai_path, state_path, name, home, edit);
    // The store consultation happens here —
    // after the operation, with the management
    // lock released (see the doc above).
    drop(lock);
    if let (Some(store), Some(reference)) = (store, &credential_change) {
        outcome.facts.credential_resolves = match store.get_credential(reference) {
            Ok(_) => Some(true),
            Err(CredentialError::Absent) => Some(false),
            Err(_) => None,
        };
    }
    outcome
}

/// [`edit_provider`] under the management
/// lock. Returns the outcome plus the changed
/// credential reference (if any) whose
/// resolution fact the caller gathers once the
/// lock is released.
fn edit_provider_locked(
    ai_path: &Path,
    state_path: &Path,
    name: &str,
    home: Option<Home>,
    edit: &ProviderEdit,
) -> (EditOutcome, Option<String>) {
    let file = AiProviders::load_from(ai_path);
    let state_now = aistate::load_from_path(state_path);
    let new_name = edit.new_name.as_deref().map(str::trim);
    let Some(target) = target_home(
        &file,
        &state_now.providers,
        name,
        new_name,
        home,
    ) else {
        return (
            EditOutcome {
                definition: EditDefinition::NotFound,
                selection: SelectionHalf::NotAttempted,
                facts: EditFacts::default(),
                state_backup: None,
            },
            None,
        );
    };
    // An explicitly addressed home that does not
    // hold the definition (nor a landed rename's
    // target) is a plain absence — report-and-
    // point must never claim a home the
    // definition does not live in.
    let present_in_target = |n: &str| match target {
        Home::AiToml => file.list.iter().any(|p| p.name == n),
        Home::State => state_now.providers.iter().any(|p| p.name == n),
    };
    if home.is_some()
        && !present_in_target(name)
        && !new_name.is_some_and(|n| present_in_target(n))
    {
        return (
            EditOutcome {
                definition: EditDefinition::NotFound,
                selection: SelectionHalf::NotAttempted,
                facts: EditFacts::default(),
                state_backup: None,
            },
            None,
        );
    }
    if target == Home::AiToml {
        return edit_in_file(ai_path, state_path, name, edit);
    }
    let (mut outcome, credential_change) = edit_in_state(ai_path, state_path, name, edit);
    // A state-home rename's selector migration is
    // a selection-phase span transaction on
    // ai.toml (the definition's own transaction
    // could not carry it — different file). It
    // runs whenever the rename landed or was
    // already in effect, so a retry after a
    // pending selector write attempts it again.
    if renaming_applies(name, edit)
        && matches!(
            outcome.definition,
            EditDefinition::Edited { .. } | EditDefinition::AlreadyApplied { .. }
        )
    {
        let migration = migrate_selector(ai_path, name, new_name.unwrap_or_default());
        if migration.migrated() {
            outcome.facts.selector_migrated = true;
        }
        if let Some(half) = migration.half() {
            let base = match outcome.selection {
                SelectionHalf::NotApplicable => SelectionHalf::NotAttempted,
                ref other => other.clone(),
            };
            outcome.selection = combine_selection(base, half);
        }
        let profile_half =
            super::migrate_profile_selections(ai_path, name, new_name.unwrap_or_default());
        if !matches!(profile_half, SelectionHalf::NotApplicable) {
            let base = match outcome.selection {
                SelectionHalf::NotApplicable => SelectionHalf::NotAttempted,
                ref other => other.clone(),
            };
            outcome.selection = combine_selection(base, profile_half);
        }
    }
    (outcome, credential_change)
}

/// Whether an edit renames the provider to a
/// different, non-empty name.
fn renaming_applies(name: &str, edit: &ProviderEdit) -> bool {
    edit.new_name
        .as_deref()
        .map(str::trim)
        .is_some_and(|n| !n.is_empty() && n != name)
}

/// The state-home edit: one strict transaction
/// computing the new list (and any rename
/// migration) from the fresh state. Returns
/// the outcome plus the changed credential
/// reference (if any) for the caller's
/// post-lock store consultation.
fn edit_in_state(
    ai_path: &Path,
    state_path: &Path,
    name: &str,
    edit: &ProviderEdit,
) -> (EditOutcome, Option<String>) {
    let opts = TransactOpts::new(STRICT_DEADLINE);
    let result = aistate::transact_state_with(state_path, &opts, |fresh| {
        let idx = fresh.providers.iter().position(|p| p.name == name);
        let Some(idx) = idx else {
            // A landed rename, re-attempted: the
            // old name is gone, but an entry under
            // the new name already holding the
            // edit's post-state resolves the
            // operation as already-applied. An
            // entry under the new name that does
            // NOT hold the post-state is a
            // different provider — the rename's
            // target name is taken.
            if let Some(raw_new) = &edit.new_name {
                let new_name = raw_new.trim();
                if !new_name.is_empty() {
                    if let Some(existing) =
                        fresh.providers.iter().find(|p| p.name == new_name)
                    {
                        if edit_already_reflected(existing, edit) {
                            let file = AiProviders::load_from(ai_path);
                            let facts = EditFacts {
                                origin_rebind_required: edit.base_url.is_some()
                                    && existing.auth == AuthMethod::Stored,
                                credential_resolves: None,
                                shadowed: file
                                    .list
                                    .iter()
                                    .any(|p| p.name == existing.name),
                                selector_migrated: false,
                            };
                            let credential_change = (existing.auth == AuthMethod::Stored
                                && edit.credential.is_some())
                            .then(|| existing.credential.clone());
                            // A landed edit re-asserts
                            // the definition (A6f-3):
                            // its selection block, if
                            // one stands, lifts.
                            let blocked: Vec<BlockedSelection> = fresh
                                
                                .blocked
                                .iter()
                                .filter(|b| b.name != existing.name)
                                .cloned()
                                .collect();
                            let ops = if blocked != fresh.blocked {
                                vec![AiStateOp::SetAiBlocked(blocked)]
                            } else {
                                Vec::new()
                            };
                            return Ok((
                                ops,
                                (EditValue::AlreadyApplied, facts, credential_change),
                            ));
                        }
                        return Err(StateRefusal::Duplicate(Home::State));
                    }
                    let file = AiProviders::load_from(ai_path);
                    if file.list.iter().any(|p| p.name == new_name) {
                        return Err(StateRefusal::Duplicate(Home::AiToml));
                    }
                }
            }
            return Err(StateRefusal::NotFound);
        };
        let current = fresh.providers[idx].clone();
        let next = apply_edit(&current, edit).map_err(StateRefusal::Validation)?;
        let file = AiProviders::load_from(ai_path);
        if next.name != current.name {
            if let Some(home) =
                name_conflict(&file.list, &fresh.providers, &next.name, Some(idx))
            {
                return Err(StateRefusal::Duplicate(home));
            }
        }
        let shadowed = file.list.iter().any(|p| p.name == current.name);
        let facts = EditFacts {
            origin_rebind_required: current.auth == AuthMethod::Stored
                && next.auth == AuthMethod::Stored
                && next.base_url != current.base_url,
            credential_resolves: None,
            shadowed,
            selector_migrated: false,
        };
        // Selection blocks (A6f-3): a landed edit
        // re-asserts the definition, so its own
        // block lifts; a rename whose pick
        // migrates is an explicit selection
        // landing, so every block lifts with it.
        let pick_migrates = next.name != current.name
            && fresh.provider.as_deref() == Some(current.name.as_str());
        let blocked_after: Vec<BlockedSelection> = if pick_migrates {
            Vec::new()
        } else {
            fresh
                
                .blocked
                .iter()
                .filter(|b| b.name != current.name)
                .cloned()
                .collect()
        };
        let block_op = if blocked_after != fresh.blocked {
            Some(AiStateOp::SetAiBlocked(blocked_after))
        } else {
            None
        };
        if next == current {
            let ops = block_op.into_iter().collect::<Vec<_>>();
            return Ok((ops, (EditValue::AlreadyApplied, facts, None)));
        }
        let mut list = fresh.providers.clone();
        list[idx] = next.clone();
        let mut ops = vec![AiStateOp::SetAiProviders(list)];
        if next.name != current.name {
            if fresh.provider.as_deref() == Some(current.name.as_str()) {
                ops.push(AiStateOp::SetAiProvider(Some(next.name.clone())));
            }
            if let Some(model) = fresh.model_for(&current.name) {
                let model = model.to_string();
                ops.push(AiStateOp::RemoveAiModel {
                    provider: current.name.clone(),
                });
                ops.push(AiStateOp::SetAiModel {
                    provider: next.name.clone(),
                    model,
                });
            }
        }
        if let Some(op) = block_op {
            ops.push(op);
        }
        // The stored reference after the edit,
        // when it differs from the one before
        // (a changed string, or a method change
        // that makes the string load-bearing):
        // the fact worth reporting is whether
        // THAT reference resolves.
        let pre_ref = (current.auth == AuthMethod::Stored).then(|| current.credential.clone());
        let post_ref = (next.auth == AuthMethod::Stored).then(|| next.credential.clone());
        let credential_change = if post_ref != pre_ref { post_ref } else { None };
        Ok((ops, (EditValue::Edited, facts, credential_change)))
    });
    let (commit, (value, facts, credential_change)) = match result {
        Ok(pair) => pair,
        Err(StateTxError::Aborted(StateRefusal::NotFound)) => {
            return (
                EditOutcome {
                    definition: EditDefinition::NotFound,
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
        Err(StateTxError::Aborted(StateRefusal::Duplicate(existing_home))) => {
            return (
                EditOutcome {
                    definition: EditDefinition::Rejected(ValidationFailure::DuplicateName {
                        name: edit
                            .new_name
                            .as_deref()
                            .map(str::trim)
                            .unwrap_or_default()
                            .to_string(),
                        existing_home,
                    }),
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
        Err(StateTxError::Aborted(StateRefusal::Validation(failure))) => {
            return (
                EditOutcome {
                    definition: EditDefinition::Rejected(failure),
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
        Err(StateTxError::Failed(e)) => {
            return (
                EditOutcome {
                    definition: EditDefinition::Failed(ManageFailure::State(e)),
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
    };
    let renamed = edit.new_name.is_some();
    (
        EditOutcome {
            definition: match value {
                EditValue::Edited => EditDefinition::Edited {
                    home: Home::State,
                    durability_uncertain: commit.durability_uncertain,
                },
                EditValue::AlreadyApplied => EditDefinition::AlreadyApplied {
                    home: Home::State,
                },
            },
            selection: if renamed {
                SelectionHalf::Landed {
                    durability_uncertain: commit.durability_uncertain,
                }
            } else {
                SelectionHalf::NotApplicable
            },
            facts,
            state_backup: commit.backup,
        },
        credential_change,
    )
}

/// A refusal raised inside the file-home edit's
/// span transaction.
enum FileEditRefusal {
    NotFound,
    Validation(ValidationFailure),
    Duplicate(Home),
    Unmanaged(String),
}

/// Whether a file-home rename's selector
/// migration rode its definition transaction.
enum SelectorRide {
    /// The selector did not name the old name.
    NotOwed,
    /// The selector already named the new name.
    AlreadyCurrent,
    /// The rewrite rode this transaction's write.
    Rode,
}

/// What the file-home edit's transaction
/// decided, carried out beside the commit.
struct FileEditValue {
    edited: bool,
    facts: EditFacts,
    credential_change: Option<String>,
    ride: SelectorRide,
}

/// The file-home edit (A6f-3): one strict,
/// verified span transaction on `ai.toml`. The
/// edit is validated as a unit against the
/// file's fresh bytes inside the lock (the same
/// `apply_edit` interpretation as the state
/// home), duplicate validation for a rename runs
/// against both homes at the same decision
/// point, and the span writer produces the new
/// bytes — or refuses them as unmanaged, in
/// which case nothing is written. A rename's
/// selector migration rides this transaction
/// (same file: the definition and its selector
/// land or fail together, so no intermediate
/// state has the entry renamed under a stale
/// selector); the state-side pick/override
/// migration runs afterwards as the rename's
/// selection phase.
fn edit_in_file(
    ai_path: &Path,
    state_path: &Path,
    name: &str,
    edit: &ProviderEdit,
) -> (EditOutcome, Option<String>) {
    let new_name = edit.new_name.as_deref().map(str::trim).unwrap_or("");
    let renaming = !new_name.is_empty() && new_name != name;
    let produced: std::rc::Rc<
        std::cell::RefCell<Option<(Vec<Provider>, Option<String>, FileEditValue)>>,
    > = std::rc::Rc::new(std::cell::RefCell::new(None));
    let opts = TransactOpts::new(STRICT_DEADLINE);
    let result = persist::transact_verified(
        ai_path,
        &opts,
        {
            let produced = produced.clone();
            move |current| -> Result<Option<String>, FileEditRefusal> {
                let Some(text) = current else {
                    return Err(FileEditRefusal::NotFound);
                };
                let parsed = AiProviders::from_toml_str(text);
                // Resolve the addressed definition
                // and the edit's post-state, or the
                // landed-rename re-attempt.
                let (current_p, next) =
                    match parsed.list.iter().position(|p| p.name == name) {
                        Some(pos) => {
                            let current_p = parsed.list[pos].clone();
                            let next = provider_from_added(
                                &apply_edit(&added_from_provider(&current_p), edit)
                                    .map_err(FileEditRefusal::Validation)?,
                            );
                            if next.name != current_p.name {
                                let conflict = parsed.list.iter().enumerate().any(|(i, p)| {
                                    i != pos && p.name.eq_ignore_ascii_case(&next.name)
                                });
                                if conflict {
                                    return Err(FileEditRefusal::Duplicate(Home::AiToml));
                                }
                                let fallbacks =
                                    aistate::load_from_path(state_path).providers;
                                if fallbacks
                                    .iter()
                                    .any(|p| p.name.eq_ignore_ascii_case(&next.name))
                                {
                                    return Err(FileEditRefusal::Duplicate(Home::State));
                                }
                            }
                            (current_p, next)
                        }
                        None => {
                            if renaming {
                                if let Some(existing) =
                                    parsed.list.iter().find(|p| p.name == new_name)
                                {
                                    if edit_already_reflected(
                                        &added_from_provider(existing),
                                        edit,
                                    ) {
                                        let existing = existing.clone();
                                        let facts = EditFacts {
                                            origin_rebind_required: edit.base_url.is_some()
                                                && existing.auth == AuthMethod::Stored,
                                            credential_resolves: None,
                                            shadowed: false,
                                            selector_migrated: false,
                                        };
                                        let credential_change =
                                            (existing.auth == AuthMethod::Stored
                                                && edit.credential.is_some())
                                            .then(|| existing.credential.clone());
                                        let value = FileEditValue {
                                            edited: false,
                                            facts,
                                            credential_change,
                                            ride: SelectorRide::NotOwed,
                                        };
                                        // The selector may
                                        // still be owed
                                        // (a hand edit
                                        // restored the old
                                        // name): fall
                                        // through to the
                                        // selector step
                                        // with the current
                                        // text as the base.
                                        let mut value = value;
                                        let mut final_text = text.to_string();
                                        match parsed.preferred.as_deref() {
                                            Some(p) if p == name => {
                                                match spanwrite::span_rewrite_selector(
                                                    text,
                                                    name,
                                                    new_name,
                                                ) {
                                                    SelectorVerdict::Applied(t2) => {
                                                        final_text = t2;
                                                        value.ride = SelectorRide::Rode;
                                                    }
                                                    SelectorVerdict::AlreadyCurrent => {
                                                        value.ride =
                                                            SelectorRide::AlreadyCurrent;
                                                    }
                                                    SelectorVerdict::NotPresent => {}
                                                    SelectorVerdict::Unmanaged(reason) => {
                                                        return Err(FileEditRefusal::Unmanaged(
                                                            reason,
                                                        ));
                                                    }
                                                }
                                            }
                                            Some(p) if p == new_name => {
                                                value.ride = SelectorRide::AlreadyCurrent;
                                            }
                                            _ => {}
                                        }
                                        let after = AiProviders::from_toml_str(&final_text);
                                        *produced.borrow_mut() = Some((
                                            after.list.clone(),
                                            after.preferred.clone(),
                                            value,
                                        ));
                                        return Ok(
                                            if final_text != text {
                                                Some(final_text)
                                            } else {
                                                None
                                            },
                                        );
                                    }
                                    return Err(FileEditRefusal::Duplicate(Home::AiToml));
                                }
                                let fallbacks = aistate::load_from_path(state_path).providers;
                                if fallbacks.iter().any(|p| p.name == new_name) {
                                    return Err(FileEditRefusal::Duplicate(Home::State));
                                }
                            }
                            return Err(FileEditRefusal::NotFound);
                        }
                    };
                let facts = EditFacts {
                    origin_rebind_required: current_p.auth == AuthMethod::Stored
                        && next.auth == AuthMethod::Stored
                        && next.base_url != current_p.base_url,
                    credential_resolves: None,
                    shadowed: false,
                    selector_migrated: false,
                };
                let pre_ref =
                    (current_p.auth == AuthMethod::Stored).then(|| current_p.credential.clone());
                let post_ref =
                    (next.auth == AuthMethod::Stored).then(|| next.credential.clone());
                let credential_change = if post_ref != pre_ref { post_ref } else { None };
                // The definition write itself.
                let (mut final_text, edited) = match spanwrite::span_edit(text, name, &next) {
                    SpanVerdict::Applied(t) => (t, true),
                    SpanVerdict::AlreadyApplied => (text.to_string(), false),
                    SpanVerdict::Unmanaged(reason) => {
                        return Err(FileEditRefusal::Unmanaged(reason));
                    }
                };
                // The selector migration rides the
                // same write (see the fn doc).
                let mut ride = SelectorRide::NotOwed;
                if renaming {
                    match parsed.preferred.as_deref() {
                        Some(p) if p == name => {
                            match spanwrite::span_rewrite_selector(&final_text, name, new_name) {
                                SelectorVerdict::Applied(t2) => {
                                    final_text = t2;
                                    ride = SelectorRide::Rode;
                                }
                                SelectorVerdict::AlreadyCurrent => {
                                    ride = SelectorRide::AlreadyCurrent;
                                }
                                SelectorVerdict::NotPresent => {}
                                SelectorVerdict::Unmanaged(reason) => {
                                    return Err(FileEditRefusal::Unmanaged(reason));
                                }
                            }
                        }
                        Some(p) if p == new_name => {
                            ride = SelectorRide::AlreadyCurrent;
                        }
                        _ => {}
                    }
                }
                let after = AiProviders::from_toml_str(&final_text);
                let value = FileEditValue {
                    edited,
                    facts,
                    credential_change,
                    ride,
                };
                *produced.borrow_mut() =
                    Some((after.list.clone(), after.preferred.clone(), value));
                Ok(if final_text != text {
                    Some(final_text)
                } else {
                    None
                })
            }
        },
        {
            let produced = produced.clone();
            move |committed: &str| {
                let binding = produced.borrow();
                let Some((list, preferred, _)) = binding.as_ref() else {
                    return false;
                };
                let after = AiProviders::from_toml_str(committed);
                after.list == *list && after.preferred == *preferred
            }
        },
    );
    let (durability_uncertain, value) = match result {
        Ok(VerifiedOutcome::Verified) => (false, produced.borrow_mut().take().map(|(_, _, v)| v)),
        Ok(VerifiedOutcome::Unchanged) => (false, produced.borrow_mut().take().map(|(_, _, v)| v)),
        Ok(VerifiedOutcome::Unconfirmed) => {
            (true, produced.borrow_mut().take().map(|(_, _, v)| v))
        }
        Err(PersistError::PostCommitDurability(_)) => {
            (true, produced.borrow_mut().take().map(|(_, _, v)| v))
        }
        Err(PersistError::Aborted(FileEditRefusal::NotFound)) => {
            return (
                EditOutcome {
                    definition: EditDefinition::NotFound,
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
        Err(PersistError::Aborted(FileEditRefusal::Validation(failure))) => {
            return (
                EditOutcome {
                    definition: EditDefinition::Rejected(failure),
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
        Err(PersistError::Aborted(FileEditRefusal::Duplicate(existing_home))) => {
            return (
                EditOutcome {
                    definition: EditDefinition::Rejected(ValidationFailure::DuplicateName {
                        name: new_name.to_string(),
                        existing_home,
                    }),
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
        Err(PersistError::Aborted(FileEditRefusal::Unmanaged(reason))) => {
            return (
                EditOutcome {
                    definition: EditDefinition::Unmanaged {
                        home: Home::AiToml,
                        reason,
                    },
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
        Err(PersistError::MalformedContent) => {
            return (
                EditOutcome {
                    definition: EditDefinition::Unmanaged {
                        home: Home::AiToml,
                        reason: "ai.toml is not valid UTF-8 text — its spans cannot be proven"
                            .to_string(),
                    },
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
        Err(PersistError::LockUnavailable(e)) => {
            return (
                EditOutcome {
                    definition: EditDefinition::Failed(ManageFailure::Append(
                        AppendFailure::LockUnavailable(e),
                    )),
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
        Err(PersistError::LockContended) => {
            return (
                EditOutcome {
                    definition: EditDefinition::Failed(ManageFailure::Append(
                        AppendFailure::LockContended,
                    )),
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
        Err(PersistError::ReadFailed(e)) => {
            return (
                EditOutcome {
                    definition: EditDefinition::Failed(ManageFailure::Append(
                        AppendFailure::ReadFailed(e),
                    )),
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
        Err(PersistError::PreCommit(e)) => {
            return (
                EditOutcome {
                    definition: EditDefinition::Failed(ManageFailure::Append(
                        AppendFailure::PreCommit(e),
                    )),
                    selection: SelectionHalf::NotAttempted,
                    facts: EditFacts::default(),
                    state_backup: None,
                },
                None,
            );
        }
    };
    let Some(value) = value else {
        // A committed transaction always ran its
        // transform; reaching here would mean the
        // mechanism broke its own contract.
        return (
            EditOutcome {
                definition: EditDefinition::Failed(ManageFailure::Append(
                    AppendFailure::PreCommit(std::io::Error::new(
                        std::io::ErrorKind::Other,
                        "the edit transaction committed without a verdict",
                    )),
                )),
                selection: SelectionHalf::NotAttempted,
                facts: EditFacts::default(),
                state_backup: None,
            },
            None,
        );
    };
    // The rename's state-side selection phase.
    let (selection, state_backup) = if renaming {
        let (half, backup) = rename_selection_in_state(state_path, name, new_name);
        let selector_half = match &value.ride {
            SelectorRide::Rode => SelectionHalf::Landed {
                durability_uncertain,
            },
            SelectorRide::AlreadyCurrent => SelectionHalf::Landed {
                durability_uncertain: false,
            },
            SelectorRide::NotOwed => SelectionHalf::NotApplicable,
        };
        let profile_half = super::migrate_profile_selections(ai_path, name, new_name);
        (
            combine_selection(combine_selection(half, selector_half), profile_half),
            backup,
        )
    } else {
        // A non-rename edit has no selection
        // component — unless a selection block
        // stands on this provider's name, which
        // the landed edit lifts (A6f-3: the
        // definition is re-asserted). That write
        // is reported as the selection half.
        match clear_block_in_state(state_path, name) {
            Some((half, backup)) => (half, backup),
            None => (SelectionHalf::NotApplicable, None),
        }
    };
    let mut facts = value.facts;
    facts.selector_migrated = matches!(value.ride, SelectorRide::Rode);
    (
        EditOutcome {
            definition: if value.edited {
                EditDefinition::Edited {
                    home: Home::AiToml,
                    durability_uncertain,
                }
            } else {
                EditDefinition::AlreadyApplied { home: Home::AiToml }
            },
            selection,
            facts,
            state_backup,
        },
        value.credential_change,
    )
}

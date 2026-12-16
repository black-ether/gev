use std::path::{Path, PathBuf};

use crate::client::{self, AiProviders, AppendFailure, Provider};
use crate::persist::{self, PersistError, TransactOpts};
use crate::aistate::{self, AiStateOp, StateTxError};

use super::selection::{activate, lift_block_for};
use super::{
    acquire_management_lock, added_from_provider, name_conflict, normalized, validate_new, Home,
    ManageFailure, SelectionHalf, ValidationFailure, STRICT_DEADLINE,
};

// ---- add_provider ----

/// The definition half of an [`add_provider`]
/// outcome.
#[derive(Debug)]
pub enum AddDefinition {
    /// Appended to `ai.toml` as a new
    /// `[[providers]]` entry (the gate's rules
    /// decided eligibility; every original byte
    /// preserved).
    Appended {
        durability_uncertain: bool,
    },
    /// Stored in the `state.toml` fallback list
    /// (the append gate found `ai.toml`
    /// ineligible — the established fallback
    /// decision, now with its validation inside
    /// the state transaction).
    StoredInState {
        durability_uncertain: bool,
    },
    /// The definition was already in effect
    /// exactly as given (a re-attempt after a
    /// committed-but-unconfirmed write, resolved
    /// by exact comparison): nothing was written
    /// again.
    AlreadyCommitted,
    /// Validation refused the definition.
    Rejected(ValidationFailure),
    /// The write itself failed.
    Failed(ManageFailure),
}

/// The outcome of [`add_provider`]: the
/// definition half and the selection half (the
/// activation of the new provider) reported
/// distinctly.
#[derive(Debug)]
pub struct AddOutcome {
    pub definition: AddDefinition,
    pub selection: SelectionHalf,
    /// A malformed state file was found during
    /// the operation and backed up to this path
    /// before the write proceeded from empty
    /// (the state layer's recovery, disclosed —
    /// see `aistate::transact_state`).
    pub state_backup: Option<PathBuf>,
}

/// The management gate's verdicts: the append
/// gate's two, plus the management duplicate
/// refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MgmtGate {
    Ineligible,
    AlreadyPresent,
    Duplicate(Home),
}

/// The management append attempt: the low-level
/// append composed with management validation,
/// in one gate closure over the fresh bytes.
/// The low-level gate runs unchanged (its
/// verdicts pass through); the duplicate
/// validation runs only over the block it
/// produced, against the effective list — the
/// file's fresh providers plus the state
/// fallbacks read at the same decision point.
/// A validation refusal discards the block:
/// nothing is written.
fn management_append(
    ai_path: &Path,
    state_path: &Path,
    provider: &Provider,
) -> MgmtAppend {
    let inner = client::append_gate(provider);
    let state_path = state_path.to_path_buf();
    let name = provider.name.clone();
    let gate = move |current: Option<&str>| -> Result<String, MgmtGate> {
        let text = current;
        match inner(current) {
            Ok(block) => {
                let file = AiProviders::from_toml_str(text.unwrap_or_default());
                let fallbacks = aistate::load_from_path(&state_path).providers;
                if let Some(home) = name_conflict(&file.list, &fallbacks, &name, None) {
                    return Err(MgmtGate::Duplicate(home));
                }
                Ok(block)
            }
            Err(client::AppendGate::Ineligible) => Err(MgmtGate::Ineligible),
            Err(client::AppendGate::AlreadyPresent) => Err(MgmtGate::AlreadyPresent),
        }
    };
    let opts = TransactOpts::new(STRICT_DEADLINE);
    let result = persist::append_locked(ai_path, &opts, gate);
    match result {
        Ok(persist::AppendOutcome::Appended) => MgmtAppend::Appended {
            durability_uncertain: false,
        },
        Ok(persist::AppendOutcome::Refused(MgmtGate::Ineligible)) => MgmtAppend::Ineligible,
        Ok(persist::AppendOutcome::Refused(MgmtGate::AlreadyPresent)) => {
            MgmtAppend::AlreadyCommitted
        }
        Ok(persist::AppendOutcome::Refused(MgmtGate::Duplicate(home))) => {
            MgmtAppend::Duplicate(home)
        }
        // The replace committed — the entry IS in
        // the file; only the durability
        // confirmation failed (amendment 5).
        Err(PersistError::PostCommitDurability(_)) => MgmtAppend::Appended {
            durability_uncertain: true,
        },
        // Non-UTF-8 contents are a property of
        // the file's contents, like unparseable
        // TOML: the gate's family, not an I/O
        // failure (the low-level append's own
        // mapping).
        Err(PersistError::MalformedContent) => MgmtAppend::Ineligible,
        Err(PersistError::LockUnavailable(e)) => {
            MgmtAppend::Failed(AppendFailure::LockUnavailable(e))
        }
        Err(PersistError::LockContended) => {
            MgmtAppend::Failed(AppendFailure::LockContended)
        }
        Err(PersistError::ReadFailed(e)) => {
            MgmtAppend::Failed(AppendFailure::ReadFailed(e))
        }
        Err(PersistError::PreCommit(e)) => MgmtAppend::Failed(AppendFailure::PreCommit(e)),
        Err(PersistError::Aborted(never)) => match never {},
    }
}

/// The management append attempt's outcomes,
/// before activation is considered.
enum MgmtAppend {
    Appended { durability_uncertain: bool },
    AlreadyCommitted,
    Ineligible,
    Duplicate(Home),
    Failed(AppendFailure),
}

/// A refusal raised inside a state transaction
/// by a management computation.
#[derive(Debug)]
pub(super) enum StateRefusal {
    Duplicate(Home),
    NotFound,
    Validation(ValidationFailure),
}

/// Add a provider definition, and activate it
/// (the pick names it) once its definition has
/// landed.
///
/// The definition goes to `ai.toml` when the
/// append gate admits it and to the `state.toml`
/// fallback list when the gate finds the file
/// ineligible — the established fallback
/// decision — with management validation
/// (duplicate names against the effective list,
/// case-insensitive) evaluated inside whichever
/// transaction writes, against fresh state. A
/// persistence failure is reported as a failure
/// and never converted into a fallback write.
///
/// Activation rides the definition's own
/// transaction when the definition lands in
/// `state.toml`, and runs as a separate
/// preference-class transaction when it lands
/// in `ai.toml`; either way its half is
/// reported distinctly, and a re-attempt after
/// an uncertain commit resolves the definition
/// as already-committed and attempts the
/// activation again.
///
/// The whole operation runs under the
/// management lock (A6f-3, see the module doc):
/// contention on it is a typed failure with
/// nothing written.
pub fn add_provider(ai_path: &Path, state_path: &Path, provider: &Provider) -> AddOutcome {
    let _lock = match acquire_management_lock(ai_path) {
        Ok(lock) => lock,
        Err(failure) => {
            return AddOutcome {
                definition: AddDefinition::Failed(failure),
                selection: SelectionHalf::NotAttempted,
                state_backup: None,
            };
        }
    };
    add_provider_locked(ai_path, state_path, provider, Activation::Global)
}

/// How an add's selection accompaniment lands
/// (E1): the legacy global activation, or the
/// profile-scoped form — no global pick is written
/// and only the added provider's own removal block
/// lifts; the host records the selection into the
/// active profile itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Activation {
    Global,
    ProfileScoped,
}

/// Add a provider WITHOUT the global activation
/// (C1 §9.3, E1): under a named profile the
/// remembered global selection is behavioral state
/// the profile regime never reads, and writing it
/// (plus clearing every removal block, as the
/// legacy activation does) would move legacy state
/// a named-profile add has no business moving. The
/// definition lands exactly as [`add_provider`]'s
/// does; the outcome's `selection` reports the
/// name-scoped block lift for the added provider
/// only. The caller records the selection into the
/// active profile (see
/// [`crate::profile::record_selection`]).
pub fn add_provider_for_profile(
    ai_path: &Path,
    state_path: &Path,
    provider: &Provider,
) -> AddOutcome {
    let _lock = match acquire_management_lock(ai_path) {
        Ok(lock) => lock,
        Err(failure) => {
            return AddOutcome {
                definition: AddDefinition::Failed(failure),
                selection: SelectionHalf::NotAttempted,
                state_backup: None,
            };
        }
    };
    add_provider_locked(ai_path, state_path, provider, Activation::ProfileScoped)
}

/// [`add_provider`] under the management lock.
fn add_provider_locked(
    ai_path: &Path,
    state_path: &Path,
    provider: &Provider,
    activation: Activation,
) -> AddOutcome {
    let provider = normalized(provider);
    if let Some(failure) = validate_new(&provider) {
        return AddOutcome {
            definition: AddDefinition::Rejected(failure),
            selection: SelectionHalf::NotAttempted,
            state_backup: None,
        };
    }
    let accompany = |state_path: &Path, name: &str| match activation {
        Activation::Global => activate(state_path, name),
        Activation::ProfileScoped => lift_block_for(state_path, name),
    };
    match management_append(ai_path, state_path, &provider) {
        MgmtAppend::Appended {
            durability_uncertain,
        } => {
            let (selection, state_backup) = accompany(state_path, &provider.name);
            AddOutcome {
                definition: AddDefinition::Appended {
                    durability_uncertain,
                },
                selection,
                state_backup,
            }
        }
        MgmtAppend::AlreadyCommitted => {
            let (selection, state_backup) = accompany(state_path, &provider.name);
            AddOutcome {
                definition: AddDefinition::AlreadyCommitted,
                selection,
                state_backup,
            }
        }
        MgmtAppend::Duplicate(existing_home) => AddOutcome {
            definition: AddDefinition::Rejected(ValidationFailure::DuplicateName {
                name: provider.name.clone(),
                existing_home,
            }),
            selection: SelectionHalf::NotAttempted,
            state_backup: None,
        },
        MgmtAppend::Failed(failure) => AddOutcome {
            definition: AddDefinition::Failed(ManageFailure::Append(failure)),
            selection: SelectionHalf::NotAttempted,
            state_backup: None,
        },
        MgmtAppend::Ineligible => add_to_state(ai_path, state_path, &provider, activation),
    }
}

/// The state-home half of an add: the
/// definition and its activation in one strict
/// state transaction, validation computed from
/// the fresh state inside the lock.
fn add_to_state(
    ai_path: &Path,
    state_path: &Path,
    provider: &Provider,
    activation: Activation,
) -> AddOutcome {
    let candidate = added_from_provider(provider);
    let name = provider.name.clone();
    let opts = TransactOpts::new(STRICT_DEADLINE);
    let result = aistate::transact_state_with(state_path, &opts, |fresh| {
        // Activation is an explicit selection
        // landing (A6f-3): recorded selection
        // blocks lift with it, in whichever
        // branch lands. The profile-scoped form
        // lifts ONLY the added provider's own
        // block and writes no pick (E1).
        let scoped = activation == Activation::ProfileScoped;
        let block_clear: Vec<AiStateOp> = if fresh.blocked.is_empty() {
            Vec::new()
        } else if scoped {
            let remaining: Vec<aistate::BlockedSelection> = fresh
                .blocked
                .iter()
                .filter(|b| b.name != name)
                .cloned()
                .collect();
            if remaining.len() != fresh.blocked.len() {
                vec![AiStateOp::SetAiBlocked(remaining)]
            } else {
                Vec::new()
            }
        } else {
            vec![AiStateOp::SetAiBlocked(Vec::new())]
        };
        if fresh.providers.iter().any(|p| *p == candidate) {
            // The exact definition is already
            // stored: the already-committed
            // resolution. The activation is
            // (re-)applied — it is idempotent,
            // and a previous attempt's pick may
            // not have landed.
            let mut ops = if scoped || fresh.provider.as_deref() == Some(name.as_str()) {
                Vec::new()
            } else {
                vec![AiStateOp::SetAiProvider(Some(name.clone()))]
            };
            ops.extend(block_clear);
            return Ok((ops, true));
        }
        let file = AiProviders::load_from(ai_path);
        if let Some(home) = name_conflict(&file.list, &fresh.providers, &name, None) {
            return Err(StateRefusal::Duplicate(home));
        }
        let mut list = fresh.providers.clone();
        list.push(candidate.clone());
        let mut ops = vec![AiStateOp::SetAiProviders(list)];
        if !scoped {
            ops.push(AiStateOp::SetAiProvider(Some(name.clone())));
        }
        ops.extend(block_clear);
        Ok((ops, false))
    });
    match result {
        Ok((commit, already)) => AddOutcome {
            definition: if already {
                AddDefinition::AlreadyCommitted
            } else {
                AddDefinition::StoredInState {
                    durability_uncertain: commit.durability_uncertain,
                }
            },
            selection: SelectionHalf::Landed {
                durability_uncertain: commit.durability_uncertain,
            },
            state_backup: commit.backup,
        },
        Err(StateTxError::Aborted(StateRefusal::Duplicate(existing_home))) => AddOutcome {
            definition: AddDefinition::Rejected(ValidationFailure::DuplicateName {
                name: provider.name.clone(),
                existing_home,
            }),
            selection: SelectionHalf::NotAttempted,
            state_backup: None,
        },
        Err(StateTxError::Aborted(_)) => unreachable!("the add computation refuses only duplicates"),
        Err(StateTxError::Failed(e)) => AddOutcome {
            definition: AddDefinition::Failed(ManageFailure::State(e)),
            selection: SelectionHalf::NotAttempted,
            state_backup: None,
        },
    }
}

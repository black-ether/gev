use std::path::{Path, PathBuf};

use crate::client::{AiProviders, Provider};
use crate::persist::{self, PersistError, TransactOpts, VerifiedOutcome};
use crate::spanwrite::{self, SelectorVerdict};
use crate::aistate::{self, AiStateOp, BlockedSelection, StateError, StateTxError};

use super::remove::EffectiveAftermath;
use super::{
    acquire_management_lock, ManageFailure, SelectionHalf, PREF_DEADLINE, STRICT_DEADLINE,
};

/// What the ai.toml selector migration did, as
/// a phase of a rename (A6f-3, carried
/// requirement 3).
pub(super) enum SelectorMigration {
    /// The file's selector did not name the old
    /// name (it names another provider, or there
    /// is none): nothing was owed.
    NotOwed,
    /// The selector already names the new name:
    /// the goal state holds, nothing was
    /// written by this phase.
    AlreadyCurrent,
    /// The selector was rewritten to the new
    /// name.
    Landed { durability_uncertain: bool },
    /// The selector write did not land
    /// (contention at the strict deadline). It
    /// is still owed; a retry of the rename
    /// attempts it again.
    Pending,
    /// The selector write failed or its span is
    /// unprovable; the reason says which. The
    /// definition half stands as reported.
    Failed(String),
}

impl SelectorMigration {
    /// This phase's contribution to the
    /// operation's selection half, when it has
    /// one (`NotOwed` contributes nothing).
    pub(super) fn half(&self) -> Option<SelectionHalf> {
        match self {
            SelectorMigration::NotOwed => None,
            SelectorMigration::AlreadyCurrent => Some(SelectionHalf::Landed {
                durability_uncertain: false,
            }),
            SelectorMigration::Landed {
                durability_uncertain,
            } => Some(SelectionHalf::Landed {
                durability_uncertain: *durability_uncertain,
            }),
            SelectorMigration::Pending => Some(SelectionHalf::Pending),
            SelectorMigration::Failed(reason) => Some(SelectionHalf::Failed(reason.clone())),
        }
    }

    /// Whether this phase performed the
    /// migration (the selector named the old
    /// name at its decision point and names the
    /// new name now, by this phase's write).
    pub(super) fn migrated(&self) -> bool {
        matches!(self, SelectorMigration::Landed { .. })
    }
}

/// Migrate the `ai.toml` top-level selector from
/// `old` to `new` as its own span transaction
/// (the selection-phase form, for a rename whose
/// definition lives in the state home — a
/// file-home rename's selector rides its
/// definition transaction instead). The decision
/// is made on the file's fresh bytes inside the
/// lock, and the committed bytes are verified
/// against the intended parse before the lock
/// releases (the `transact_verified`
/// discipline), so the verdict is about the
/// bytes this transaction committed.
pub(super) fn migrate_selector(ai_path: &Path, old: &str, new: &str) -> SelectorMigration {
    let produced: std::rc::Rc<std::cell::RefCell<Option<(Vec<Provider>, Option<String>)>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let verdict: std::rc::Rc<std::cell::RefCell<Option<SelectorMigration>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let opts = TransactOpts::new(STRICT_DEADLINE);
    let result = persist::transact_verified(
        ai_path,
        &opts,
        |current| {
            let Some(text) = current else {
                *verdict.borrow_mut() = Some(SelectorMigration::NotOwed);
                return Ok(None);
            };
            let parsed = AiProviders::from_toml_str(text);
            match parsed.preferred.as_deref() {
                Some(p) if p == new => {
                    *verdict.borrow_mut() = Some(SelectorMigration::AlreadyCurrent);
                    Ok(None)
                }
                Some(p) if p == old => match spanwrite::span_rewrite_selector(text, old, new) {
                    SelectorVerdict::Applied(next_text) => {
                        let after = AiProviders::from_toml_str(&next_text);
                        *produced.borrow_mut() =
                            Some((after.list.clone(), after.preferred.clone()));
                        *verdict.borrow_mut() = Some(SelectorMigration::Landed {
                            durability_uncertain: false,
                        });
                        Ok(Some(next_text))
                    }
                    SelectorVerdict::AlreadyCurrent => {
                        *verdict.borrow_mut() = Some(SelectorMigration::AlreadyCurrent);
                        Ok(None)
                    }
                    SelectorVerdict::NotPresent => {
                        *verdict.borrow_mut() = Some(SelectorMigration::NotOwed);
                        Ok(None)
                    }
                    SelectorVerdict::Unmanaged(reason) => Err(reason),
                },
                _ => {
                    *verdict.borrow_mut() = Some(SelectorMigration::NotOwed);
                    Ok(None)
                }
            }
        },
        |committed| {
            let binding = produced.borrow();
            let Some((list, preferred)) = binding.as_ref() else {
                return false;
            };
            let after = AiProviders::from_toml_str(committed);
            after.list == *list && after.preferred == *preferred
        },
    );
    match result {
        Ok(VerifiedOutcome::Verified) => verdict
            .borrow_mut()
            .take()
            .unwrap_or(SelectorMigration::NotOwed),
        Ok(VerifiedOutcome::Unconfirmed) => SelectorMigration::Landed {
            durability_uncertain: true,
        },
        Ok(VerifiedOutcome::Unchanged) => verdict
            .borrow_mut()
            .take()
            .unwrap_or(SelectorMigration::NotOwed),
        Err(PersistError::PostCommitDurability(_)) => SelectorMigration::Landed {
            durability_uncertain: true,
        },
        Err(PersistError::Aborted(reason)) => SelectorMigration::Failed(reason),
        Err(PersistError::LockContended) => SelectorMigration::Pending,
        Err(PersistError::MalformedContent) => SelectorMigration::Failed(
            "ai.toml is not valid UTF-8 text — its selector cannot be proven".to_string(),
        ),
        Err(e) => SelectorMigration::Failed(e.to_string()),
    }
}

/// The wording a selection block carries (A6f-3,
/// carried requirement 4): it names the removal
/// and what now stands under the name, so the
/// send refusal the block produces explains
/// itself.
pub(super) fn blocked_reason(name: &str, aftermath: &EffectiveAftermath) -> String {
    match aftermath {
        EffectiveAftermath::Promoted { base_url, .. } => format!(
            "provider \"{name}\" was removed and a different definition now stands under its name (endpoint {base_url}); sends to that name stay blocked until a provider is explicitly selected"
        ),
        EffectiveAftermath::DefaultRestored => format!(
            "provider \"{name}\" was removed and the built-in default provider now stands in; sends stay blocked until a provider is explicitly selected"
        ),
        EffectiveAftermath::NameVacated => format!(
            "provider \"{name}\" was removed and nothing stands under its name; sends stay blocked until a provider is explicitly selected"
        ),
        _ => format!(
            "provider \"{name}\" was removed; sends to that name stay blocked until a provider is explicitly selected"
        ),
    }
}

/// What a removal's selector-clearing phase did.
pub(super) enum SelectorClear {
    /// The file stated no selector (any more):
    /// nothing was owed.
    NotOwed,
    /// The selector line was cleared.
    Cleared { durability_uncertain: bool },
    /// The clearing write did not land
    /// (contention at the strict deadline). It
    /// is still owed; a retry of the removal
    /// attempts it again.
    Pending,
    /// The clearing failed or its span is
    /// unprovable. The definition half stands as
    /// reported.
    Failed(String),
}

impl SelectorClear {
    /// This phase's contribution to the
    /// operation's selection half, when it has
    /// one (`NotOwed` contributes nothing).
    pub(super) fn half(&self) -> Option<SelectionHalf> {
        match self {
            SelectorClear::NotOwed => None,
            SelectorClear::Cleared {
                durability_uncertain,
            } => Some(SelectionHalf::Landed {
                durability_uncertain: *durability_uncertain,
            }),
            SelectorClear::Pending => Some(SelectionHalf::Pending),
            SelectorClear::Failed(reason) => Some(SelectionHalf::Failed(reason.clone())),
        }
    }
}

/// Clear the `ai.toml` top-level selector as its
/// own span transaction (the selection-phase
/// form, for a removal whose definition lives in
/// the state home — a file-home removal's
/// clearing rides its definition transaction
/// instead). The decision is made on the file's
/// fresh bytes inside the lock, and the
/// committed bytes are verified before the lock
/// releases (the `transact_verified`
/// discipline).
pub(super) fn clear_selector(ai_path: &Path) -> SelectorClear {
    let produced: std::rc::Rc<std::cell::RefCell<Option<Vec<Provider>>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let verdict: std::rc::Rc<std::cell::RefCell<Option<SelectorClear>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    let opts = TransactOpts::new(STRICT_DEADLINE);
    let result = persist::transact_verified(
        ai_path,
        &opts,
        |current| {
            let Some(text) = current else {
                *verdict.borrow_mut() = Some(SelectorClear::NotOwed);
                return Ok(None);
            };
            let parsed = AiProviders::from_toml_str(text);
            if parsed.preferred.is_none() {
                *verdict.borrow_mut() = Some(SelectorClear::NotOwed);
                return Ok(None);
            }
            match spanwrite::span_clear_selector(text) {
                SelectorVerdict::Applied(next_text) => {
                    let after = AiProviders::from_toml_str(&next_text);
                    *produced.borrow_mut() = Some(after.list.clone());
                    *verdict.borrow_mut() = Some(SelectorClear::Cleared {
                        durability_uncertain: false,
                    });
                    Ok(Some(next_text))
                }
                SelectorVerdict::NotPresent => {
                    *verdict.borrow_mut() = Some(SelectorClear::NotOwed);
                    Ok(None)
                }
                SelectorVerdict::AlreadyCurrent => {
                    *verdict.borrow_mut() = Some(SelectorClear::NotOwed);
                    Ok(None)
                }
                SelectorVerdict::Unmanaged(reason) => Err(reason),
            }
        },
        |committed| {
            let binding = produced.borrow();
            let Some(list) = binding.as_ref() else {
                return false;
            };
            let after = AiProviders::from_toml_str(committed);
            after.list == *list && after.preferred.is_none()
        },
    );
    match result {
        Ok(VerifiedOutcome::Verified) | Ok(VerifiedOutcome::Unchanged) => verdict
            .borrow_mut()
            .take()
            .unwrap_or(SelectorClear::NotOwed),
        Ok(VerifiedOutcome::Unconfirmed) => SelectorClear::Cleared {
            durability_uncertain: true,
        },
        Err(PersistError::PostCommitDurability(_)) => SelectorClear::Cleared {
            durability_uncertain: true,
        },
        Err(PersistError::Aborted(reason)) => SelectorClear::Failed(reason),
        Err(PersistError::LockContended) => SelectorClear::Pending,
        Err(PersistError::MalformedContent) => SelectorClear::Failed(
            "ai.toml is not valid UTF-8 text — its selector cannot be proven".to_string(),
        ),
        Err(e) => SelectorClear::Failed(e.to_string()),
    }
}

/// Clear the selection block recorded for
/// `name`, when one exists (the lift a landed
/// edit of a blocked provider performs, A6f-3):
/// a preference-class transaction that reports
/// its half only when a block was actually
/// there to clear (`None` = no block, no write,
/// no half).
pub(super) fn clear_block_in_state(
    state_path: &Path,
    name: &str,
) -> Option<(SelectionHalf, Option<PathBuf>)> {
    let opts = TransactOpts::new(PREF_DEADLINE);
    let result = aistate::transact_state_with(state_path, &opts, |fresh| {
        if !fresh.blocked.iter().any(|b| b.name == name) {
            return Ok::<_, std::convert::Infallible>((Vec::new(), false));
        }
        let blocked: Vec<BlockedSelection> = fresh
            
            .blocked
            .iter()
            .filter(|b| b.name != name)
            .cloned()
            .collect();
        Ok((vec![AiStateOp::SetAiBlocked(blocked)], true))
    });
    match result {
        Ok((commit, true)) => Some((
            SelectionHalf::Landed {
                durability_uncertain: commit.durability_uncertain,
            },
            commit.backup,
        )),
        Ok((_, false)) => None,
        Err(StateTxError::Aborted(never)) => match never {},
        Err(StateTxError::Failed(StateError::LockContended)) => {
            Some((SelectionHalf::Pending, None))
        }
        Err(StateTxError::Failed(e)) => Some((SelectionHalf::Failed(e.to_string()), None)),
    }
}

/// The state-side selection migration a
/// file-home rename owes (the pick and the model
/// override follow the new name), as a
/// preference-class transaction computed from
/// the fresh state.
pub(super) fn rename_selection_in_state(
    state_path: &Path,
    old: &str,
    new: &str,
) -> (SelectionHalf, Option<PathBuf>) {
    let opts = TransactOpts::new(PREF_DEADLINE);
    let result = aistate::transact_state_with(state_path, &opts, |fresh| {
        let mut ops = Vec::new();
        let pick_migrates = fresh.provider.as_deref() == Some(old);
        if pick_migrates {
            ops.push(AiStateOp::SetAiProvider(Some(new.to_string())));
        }
        if let Some(model) = fresh.model_for(old) {
            let model = model.to_string();
            ops.push(AiStateOp::RemoveAiModel {
                provider: old.to_string(),
            });
            ops.push(AiStateOp::SetAiModel {
                provider: new.to_string(),
                model,
            });
        }
        // Selection blocks (A6f-3): a pick that
        // migrates is an explicit selection
        // landing — every block lifts with it.
        // Otherwise the renamed provider's own
        // block lifts (this write re-asserts its
        // definition); other names' blocks stand.
        let blocked: Vec<BlockedSelection> = if pick_migrates {
            Vec::new()
        } else {
            fresh
                
                .blocked
                .iter()
                .filter(|b| b.name != old)
                .cloned()
                .collect()
        };
        if blocked != fresh.blocked {
            ops.push(AiStateOp::SetAiBlocked(blocked));
        }
        Ok::<_, std::convert::Infallible>((ops, ()))
    });
    match result {
        Ok((commit, ())) => (
            SelectionHalf::Landed {
                durability_uncertain: commit.durability_uncertain,
            },
            commit.backup,
        ),
        Err(StateTxError::Aborted(never)) => match never {},
        Err(StateTxError::Failed(StateError::LockContended)) => (SelectionHalf::Pending, None),
        Err(StateTxError::Failed(e)) => (SelectionHalf::Failed(e.to_string()), None),
    }
}

/// Run the separate preference-class selection
/// transaction (the pick write an `ai.toml`-home
/// operation owes after its definition lands)
/// and report its half.
pub(super) fn activate(state_path: &Path, name: &str) -> (SelectionHalf, Option<PathBuf>) {
    let opts = TransactOpts::new(PREF_DEADLINE);
    // Activation is an explicit selection landing
    // (A6f-3): any recorded selection blocks lift
    // with it — the user has chosen a provider,
    // which is what every block waits for.
    let result = aistate::transact_state_with(state_path, &opts, |fresh| {
        let mut ops = vec![AiStateOp::SetAiProvider(Some(name.to_string()))];
        if !fresh.blocked.is_empty() {
            ops.push(AiStateOp::SetAiBlocked(Vec::new()));
        }
        Ok::<_, std::convert::Infallible>((ops, ()))
    });
    match result {
        Ok((commit, ())) => (
            SelectionHalf::Landed {
                durability_uncertain: commit.durability_uncertain,
            },
            commit.backup,
        ),
        Err(StateTxError::Aborted(never)) => match never {},
        Err(StateTxError::Failed(StateError::LockContended)) => (SelectionHalf::Pending, None),
        Err(StateTxError::Failed(e)) => (SelectionHalf::Failed(e.to_string()), None),
    }
}

/// The outcome of [`select_provider`].
#[derive(Debug)]
pub enum SelectOutcome {
    /// The selection (and any block lift it
    /// carried) is on disk.
    Landed {
        /// A removal block named this provider
        /// and the selection lifted it.
        lifted_block: bool,
        durability_uncertain: bool,
    },
    /// The state write did not land before the
    /// preference deadline (contention). Nothing
    /// was written; the caller may retry the
    /// selection — the intent is unchanged.
    Pending {
        /// A removal block names this provider
        /// (judged on the fresh state the write
        /// contended with — the lift is still
        /// owed).
        lifted_block: bool,
    },
    /// The selection could not be performed.
    Failed(ManageFailure),
}

/// Record an explicit provider selection (A6g
/// step 2, carried requirement 1): the state pick
/// moves to `name`, and a removal block recorded
/// against THAT name lifts in the same
/// transaction — an explicit selection is what
/// every block waits for. The lift is
/// name-scoped: blocks recorded against other
/// names are untouched (contrast `activate`,
/// where a newly added provider's selection
/// clears every block — the add is a stronger
/// act, pinned at A6f-3). A model selection is
/// not a provider selection and never comes
/// through here.
///
/// The pick is a selection, not a definition:
/// `name` is not required to resolve to a listed
/// provider (the historical pick semantics — an
/// absent pick falls through at resolution). The
/// whole operation runs under the management
/// lock, like every management write, and the
/// state write is preference-class.
pub fn select_provider(ai_path: &Path, state_path: &Path, name: &str) -> SelectOutcome {
    let _lock = match acquire_management_lock(ai_path) {
        Ok(lock) => lock,
        Err(failure) => return SelectOutcome::Failed(failure),
    };
    let opts = TransactOpts::new(PREF_DEADLINE);
    let result = aistate::transact_state_with(state_path, &opts, |fresh| {
        let lifted = fresh.blocked.iter().any(|b| b.name == name);
        let mut ops = Vec::new();
        if fresh.provider.as_deref() != Some(name) {
            ops.push(AiStateOp::SetAiProvider(Some(name.to_string())));
        }
        if lifted {
            let blocked: Vec<BlockedSelection> = fresh
                
                .blocked
                .iter()
                .filter(|b| b.name != name)
                .cloned()
                .collect();
            ops.push(AiStateOp::SetAiBlocked(blocked));
        }
        Ok::<_, std::convert::Infallible>((ops, lifted))
    });
    match result {
        Ok((commit, lifted)) => SelectOutcome::Landed {
            lifted_block: lifted,
            durability_uncertain: commit.durability_uncertain,
        },
        Err(StateTxError::Aborted(never)) => match never {},
        Err(StateTxError::Failed(StateError::LockContended)) => {
            // The lift question is answered from a
            // plain read: the retry needs to know
            // whether a block is at stake.
            let lifted = aistate::load_from_path(state_path)
                .blocked
                .iter()
                .any(|b| b.name == name);
            SelectOutcome::Pending {
                lifted_block: lifted,
            }
        }
        Err(StateTxError::Failed(e)) => SelectOutcome::Failed(ManageFailure::State(e)),
    }
}

/// Lift ONLY the named provider's removal block,
/// computed from the fresh slice inside the
/// transaction: the profile-scoped add's whole
/// state accompaniment.
pub(super) fn lift_block_for(state_path: &Path, name: &str) -> (SelectionHalf, Option<PathBuf>) {
    let opts = TransactOpts::new(PREF_DEADLINE);
    let name = name.to_string();
    let result = aistate::transact_state_with(state_path, &opts, |fresh| {
        let remaining: Vec<aistate::BlockedSelection> = fresh
            .blocked
            .iter()
            .filter(|b| b.name != name)
            .cloned()
            .collect();
        let ops = if remaining.len() != fresh.blocked.len() {
            vec![AiStateOp::SetAiBlocked(remaining)]
        } else {
            Vec::new()
        };
        Ok::<_, std::convert::Infallible>((ops, ()))
    });
    match result {
        Ok((commit, ())) => (
            SelectionHalf::Landed {
                durability_uncertain: commit.durability_uncertain,
            },
            commit.backup,
        ),
        Err(StateTxError::Aborted(never)) => match never {},
        Err(StateTxError::Failed(StateError::LockContended)) => (SelectionHalf::Pending, None),
        Err(StateTxError::Failed(e)) => (SelectionHalf::Failed(e.to_string()), None),
    }
}

use std::path::{Path, PathBuf};

use crate::client::{AiProviders, AppendFailure, AuthMethod, Provider};
use crate::persist::{self, PersistError, TransactOpts, VerifiedOutcome};
use crate::spanwrite::{self, SelectorVerdict, SpanVerdict};
use crate::aistate::{self, AddedProvider, AiStateOp, BlockedSelection, StateError, StateTxError};

use super::selection::{blocked_reason, clear_selector, SelectorClear};
use super::{
    acquire_management_lock, added_from_provider, combine_selection, effective_list,
    provider_from_added, Home, ManageFailure, SelectionHalf, PREF_DEADLINE, STRICT_DEADLINE,
};

// ---- remove_provider ----

/// The definition half of a [`remove_provider`]
/// outcome.
#[derive(Debug)]
pub enum RemoveDefinition {
    /// The definition was removed from the
    /// named home.
    Removed {
        home: Home,
        durability_uncertain: bool,
    },
    /// The addressed definition is already
    /// absent (a re-attempt after a
    /// committed-but-unconfirmed removal, or a
    /// removal of what was never there in the
    /// addressed sense): the operation's goal
    /// state — the definition is not in effect
    /// from that home — already holds, so the
    /// re-attempt resolves as complete rather
    /// than erroring (the A6c-3 pattern).
    AlreadyApplied,
    /// The definition lives in `ai.toml` but its
    /// span is not provable by the span writer
    /// (A6f-3): the reason says why. Nothing was
    /// written, and no selection cleanup ran —
    /// the provider still exists.
    Unmanaged { home: Home, reason: String },
    /// The definition is not in the addressed
    /// home, but a definition under the same
    /// name exists in the other home (named
    /// here): the caller's addressing was
    /// wrong in a way that matters — the
    /// provider they may believe removed is
    /// still defined.
    NotFound { present_in: Option<Home> },
    /// The removal's write itself failed.
    Failed(ManageFailure),
}

/// What becomes effective under a removed
/// provider's name — the removal disclosure
/// (safeguard: a removal never silently
/// authorizes transmission to a different
/// endpoint, even under the same provider
/// name; the outcome names what stands in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffectiveAftermath {
    /// The removed definition was not the
    /// effective one (it was shadowed); the
    /// effective set is unchanged.
    NoEffectiveChange,
    /// The name is simply vacated: no other
    /// definition stands under it, and other
    /// providers remain.
    NameVacated,
    /// A different definition now stands
    /// effective under the removed provider's
    /// name — a shadowed definition promoted.
    /// Its home and endpoint are named: this is
    /// where sends to that provider name now
    /// go.
    Promoted {
        name: String,
        home: Home,
        base_url: String,
    },
    /// The removal emptied the provider set:
    /// the built-in default provider stands in
    /// (the parser's empty-set behavior), as it
    /// does for a fresh install.
    DefaultRestored,
}

/// The fate of a removed provider's credential
/// reference (D7): removal never deletes a
/// credential — it reports whether the
/// reference is still in use or has become an
/// orphan the user may delete explicitly
/// through the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialFate {
    /// The removed provider referenced no
    /// credential (not a `stored` provider, or
    /// an empty reference).
    NotApplicable,
    /// Another definition — in either home,
    /// effective or shadowed — still references
    /// the same credential; the names are
    /// listed. Deleting it would break them.
    StillReferenced { by: Vec<String> },
    /// No remaining definition references the
    /// credential: it is orphaned. It remains
    /// stored until explicitly deleted through
    /// the credential store.
    Orphaned,
}

/// The outcome of [`remove_provider`].
#[derive(Debug)]
pub struct RemoveOutcome {
    pub definition: RemoveDefinition,
    /// The cleanup half: in the state home the
    /// pick clearing and override dropping ride
    /// the removal's own transaction, so a
    /// landed removal reports them landed with
    /// it. `NotAttempted` whenever the removal
    /// itself did not land (nothing was
    /// cleaned, because the provider still
    /// exists).
    pub selection: SelectionHalf,
    pub credential: CredentialFate,
    /// What stands effective under the removed
    /// name now; present exactly when a removal
    /// landed.
    pub aftermath: Option<EffectiveAftermath>,
    /// The state pick named the removed
    /// provider and was cleared in the same
    /// transaction.
    pub pick_cleared: bool,
    /// A model override keyed by the removed
    /// provider's name was dropped in the same
    /// transaction.
    pub overrides_dropped: bool,
    /// The `ai.toml` selector named the removed
    /// provider, the removal changed what that
    /// name resolves to, and the selector was
    /// cleared as part of the operation (A6f-3,
    /// carried requirement 3) — it never stays
    /// pointing at a promoted or default
    /// definition the user did not choose.
    pub selector_cleared: bool,
    /// The removal promoted a shadowed
    /// definition or restored the built-in
    /// default under a name that was the
    /// selected provider, and a selection block
    /// was recorded for the name (A6f-3, carried
    /// requirement 4): sends under that name
    /// refuse until the user explicitly selects
    /// a provider. The disclosure in `aftermath`
    /// stands as well — both, not either.
    pub selection_blocked: bool,
    /// A malformed state file was found during
    /// the operation and backed up to this path
    /// before the write proceeded from empty.
    pub state_backup: Option<PathBuf>,
}

/// The removal disclosure over two effective
/// lists (before / after), shared by both homes'
/// removals (A6f-3): whether the removed
/// definition was the effective one under its
/// name, what stands there now (`standing_home`
/// says which home the standing definition lives
/// in), and whether the set fell back to the
/// built-in default (`default_restored`, judged
/// by the caller over its own post-state — the
/// empty-set stand-in's exact shape differs per
/// home).
fn aftermath_core(
    pre: &[Provider],
    post: &[Provider],
    removed: &Provider,
    standing_home: Home,
    default_restored: bool,
) -> EffectiveAftermath {
    let was_effective = pre
        .iter()
        .find(|p| p.name == removed.name)
        .is_some_and(|p| *p == *removed);
    if !was_effective {
        return EffectiveAftermath::NoEffectiveChange;
    }
    if let Some(standing) = post.iter().find(|p| p.name == removed.name) {
        return EffectiveAftermath::Promoted {
            name: removed.name.clone(),
            home: standing_home,
            base_url: standing.base_url.clone(),
        };
    }
    if default_restored {
        return EffectiveAftermath::DefaultRestored;
    }
    EffectiveAftermath::NameVacated
}

/// Compute the removal disclosure from the two
/// homes' definition lists before and after a
/// state-home removal (the file list is the same
/// in both).
fn removal_aftermath(
    file_list: &[Provider],
    pre_fallbacks: &[AddedProvider],
    post_fallbacks: &[AddedProvider],
    removed: &AddedProvider,
) -> EffectiveAftermath {
    let removed_provider = provider_from_added(removed);
    let pre = effective_list(
        &AiProviders {
            list: file_list.to_vec(),
            ..AiProviders::default()
        },
        pre_fallbacks,
    );
    let post = effective_list(
        &AiProviders {
            list: file_list.to_vec(),
            ..AiProviders::default()
        },
        post_fallbacks,
    );
    let standing_home = if file_list.iter().any(|p| p.name == removed.name) {
        Home::AiToml
    } else {
        Home::State
    };
    // Nothing stands under the name. The set is
    // empty — the built-in default stands in —
    // exactly when no fallback remains and the
    // file contributes only its own stand-in
    // (an absent/empty file's parsed list is
    // the default alone; a user-defined entry
    // identical to the default in every field
    // is indistinguishable from it, and behaves
    // identically).
    let default_restored = post_fallbacks.is_empty()
        && file_list.len() == 1
        && file_list[0] == Provider::default_openrouter();
    aftermath_core(&pre, &post, &removed_provider, standing_home, default_restored)
}

/// Scan both homes' remaining definitions (all
/// of them, shadowed included — a shadowed
/// definition is a real definition whose sends
/// would break the same way) for references to
/// the removed provider's credential.
fn credential_fate(
    file_list: &[Provider],
    post_fallbacks: &[AddedProvider],
    removed: &AddedProvider,
) -> CredentialFate {
    if removed.auth != AuthMethod::Stored || removed.credential.is_empty() {
        return CredentialFate::NotApplicable;
    }
    let mut by: Vec<String> = Vec::new();
    for p in file_list {
        if p.auth == AuthMethod::Stored && p.credential == removed.credential {
            by.push(p.name.clone());
        }
    }
    for p in post_fallbacks {
        if p.auth == AuthMethod::Stored && p.credential == removed.credential {
            by.push(p.name.clone());
        }
    }
    if by.is_empty() {
        CredentialFate::Orphaned
    } else {
        CredentialFate::StillReferenced { by }
    }
}

/// What a state-home removal's computation
/// decided, carried out beside the commit.
enum RemoveValue {
    Removed {
        aftermath: EffectiveAftermath,
        credential: CredentialFate,
        pick_cleared: bool,
        overrides_dropped: bool,
        selection_blocked: bool,
        selector_owed: bool,
    },
    Absent,
}

/// Remove a provider definition, with the
/// selection cleanup the removal implies: when
/// the state pick names the provider it is
/// cleared, and a model override keyed by its
/// name is dropped — in the state home both
/// ride the removal's own transaction, so the
/// definition and its cleanup land or fail
/// together, never half-applied.
///
/// The removal never deletes the provider's
/// credential (D7): the outcome reports whether
/// the reference is still used by another
/// definition or has become orphaned, and
/// names what becomes effective under the
/// removed name ([`EffectiveAftermath`]) — a
/// promoted shadowed definition or the restored
/// built-in default is disclosed, never silent.
///
/// Both homes are fully operational (A6f-3):
/// the file home removes through the span
/// writer inside a verified span transaction —
/// the selector clearing rides that same write
/// when the selector names the removed provider
/// — and the state-side cleanup (pick, override,
/// and the requirement-4 selection block) runs
/// as a following preference-class transaction,
/// reported as the outcome's selection half. A
/// file entry whose span is not provable
/// resolves as [`RemoveDefinition::Unmanaged`]:
/// nothing is written and no cleanup runs — the
/// provider still exists. When a removal
/// promotes a shadowed definition or restores
/// the default under a name that was the
/// selected provider, a selection block is
/// recorded for the name (carried requirement
/// 4): disclosure in the outcome AND the block —
/// sends under that name refuse until the user
/// explicitly selects a provider.
///
/// The whole operation runs under the
/// management lock (A6f-3, see the module doc):
/// contention on it is a typed failure with
/// nothing written.
pub fn remove_provider(
    ai_path: &Path,
    state_path: &Path,
    name: &str,
    home: Option<Home>,
) -> RemoveOutcome {
    let _lock = match acquire_management_lock(ai_path) {
        Ok(lock) => lock,
        Err(failure) => {
            return RemoveOutcome {
                definition: RemoveDefinition::Failed(failure),
                selection: SelectionHalf::NotAttempted,
                credential: CredentialFate::NotApplicable,
                aftermath: None,
                pick_cleared: false,
                overrides_dropped: false,
                selector_cleared: false,
                selection_blocked: false,
                state_backup: None,
            };
        }
    };
    remove_provider_locked(ai_path, state_path, name, home)
}

/// [`remove_provider`] under the management
/// lock.
fn remove_provider_locked(
    ai_path: &Path,
    state_path: &Path,
    name: &str,
    home: Option<Home>,
) -> RemoveOutcome {
    let file = AiProviders::load_from(ai_path);
    let state_now = aistate::load_from_path(state_path);
    let in_file = file.list.iter().any(|p| p.name == name);
    let in_state = state_now.providers.iter().any(|p| p.name == name);
    let absent = |present_in: Option<Home>| RemoveOutcome {
        definition: match (home, present_in) {
            (Some(_), Some(other)) => RemoveDefinition::NotFound {
                present_in: Some(other),
            },
            _ => RemoveDefinition::AlreadyApplied,
        },
        selection: SelectionHalf::NotAttempted,
        credential: CredentialFate::NotApplicable,
        aftermath: None,
        pick_cleared: false,
        overrides_dropped: false,
        selector_cleared: false,
        selection_blocked: false,
        state_backup: None,
    };
    let target = match home {
        Some(h) => h,
        None if in_file => Home::AiToml,
        None if in_state => Home::State,
        // Defined nowhere: a file-home re-attempt
        // may still owe its selection phase (the
        // definition landed in an earlier call
        // whose cleanup pended) — remove_from_file
        // decides owed-vs-plain on fresh reads.
        None => return remove_from_file(ai_path, state_path, name),
    };
    match target {
        Home::AiToml => {
            if !in_file {
                if in_state {
                    return absent(Some(Home::State));
                }
                // The owed-selection re-attempt (see
                // the None arm above).
                return remove_from_file(ai_path, state_path, name);
            }
            remove_from_file(ai_path, state_path, name)
        }
        Home::State => {
            if !in_state {
                if in_file {
                    return absent(Some(Home::AiToml));
                }
                // Absent from both homes: the
                // owed-selection re-attempt route
                // (shared with the file home).
                return remove_from_file(ai_path, state_path, name);
            }
            let (mut outcome, selector_owed) = remove_from_state(ai_path, state_path, name);
            // The selector phase (carried
            // requirement 3): owed when the landed
            // removal changed what the selector's
            // name resolves to. It runs after the
            // definition transaction — different
            // file — and its result folds into the
            // selection half, distinctly (§7).
            if selector_owed {
                let clear = clear_selector(ai_path);
                if matches!(clear, SelectorClear::Cleared { .. }) {
                    outcome.selector_cleared = true;
                }
                if let Some(half) = clear.half() {
                    let base = match outcome.selection {
                        SelectionHalf::NotApplicable => SelectionHalf::NotAttempted,
                        ref other => other.clone(),
                    };
                    outcome.selection = combine_selection(base, half);
                }
            }
            outcome
        }
    }
}

/// The state-home removal: one strict
/// transaction computing the new list, the
/// cleanup, the credential fate, the aftermath,
/// and the requirement-4 selection block from
/// the fresh state. Returns the outcome plus
/// whether the ai.toml selector phase is owed
/// (the selector names the removed provider and
/// the removal changed what that name resolves
/// to — the caller's separate span transaction
/// handles it, since it is a different file).
fn remove_from_state(
    ai_path: &Path,
    state_path: &Path,
    name: &str,
) -> (RemoveOutcome, bool) {
    let opts = TransactOpts::new(STRICT_DEADLINE);
    let compute = |fresh: &aistate::AiSlice| -> Result<
        (Vec<AiStateOp>, RemoveValue),
        std::convert::Infallible,
    > {
        let Some(idx) = fresh.providers.iter().position(|p| p.name == name) else {
            return Ok((Vec::new(), RemoveValue::Absent));
        };
        let removed = fresh.providers[idx].clone();
        let mut post = fresh.providers.clone();
        post.remove(idx);
        let file = AiProviders::load_from(ai_path);
        let aftermath = removal_aftermath(&file.list, &fresh.providers, &post, &removed);
        let fate = credential_fate(&file.list, &post, &removed);
        let pick_cleared = fresh.provider.as_deref() == Some(name);
        let overrides_dropped = fresh.models.iter().any(|(n, _)| n == name);
        let selector_named = file.preferred.as_deref() == Some(name);
        let profile_selected = super::profiles_selecting(ai_path, name);
        let selector_owed =
            selector_named && aftermath != EffectiveAftermath::NoEffectiveChange;
        // The requirement-4 block (A6f-3,
        // extended at A6g step 1): a promotion, a
        // default restoration, OR a vacated name
        // under a name that was the selected
        // provider (the state pick, or the
        // ai.toml selector) blocks the name until
        // an explicit selection. The NameVacated
        // extension is the same rule's completion:
        // removing the selected provider must not
        // implicitly authorize transmission to
        // whatever the fallthrough would hand the
        // session instead. It rides this
        // transaction, with the cleanup it
        // belongs to. A stale block on the name
        // (from an earlier removal) is replaced,
        // never duplicated.
        let selection_blocked = matches!(
            aftermath,
            EffectiveAftermath::Promoted { .. }
                | EffectiveAftermath::DefaultRestored
                | EffectiveAftermath::NameVacated
        ) && (pick_cleared || selector_named || profile_selected);
        let mut blocked: Vec<BlockedSelection> = fresh
            
            .blocked
            .iter()
            .filter(|b| b.name != name)
            .cloned()
            .collect();
        if selection_blocked {
            blocked.push(BlockedSelection {
                name: name.to_string(),
                reason: blocked_reason(name, &aftermath),
            });
        }
        let mut ops = vec![AiStateOp::SetAiProviders(post)];
        if pick_cleared {
            ops.push(AiStateOp::SetAiProvider(None));
        }
        if overrides_dropped {
            ops.push(AiStateOp::RemoveAiModel {
                provider: name.to_string(),
            });
        }
        if blocked != fresh.blocked {
            ops.push(AiStateOp::SetAiBlocked(blocked));
        }
        Ok((
            ops,
            RemoveValue::Removed {
                aftermath,
                credential: fate,
                pick_cleared,
                overrides_dropped,
                selection_blocked,
                selector_owed,
            },
        ))
    };
    let result = aistate::transact_state_with(state_path, &opts, compute);
    match result {
        Ok((commit, RemoveValue::Removed {
            aftermath,
            credential,
            pick_cleared,
            overrides_dropped,
            selection_blocked,
            selector_owed,
        })) => (
            RemoveOutcome {
                definition: RemoveDefinition::Removed {
                    home: Home::State,
                    durability_uncertain: commit.durability_uncertain,
                },
                selection: SelectionHalf::Landed {
                    durability_uncertain: commit.durability_uncertain,
                },
                credential,
                aftermath: Some(aftermath),
                pick_cleared,
                overrides_dropped,
                selector_cleared: false,
                selection_blocked,
                state_backup: commit.backup,
            },
            selector_owed,
        ),
        Ok((commit, RemoveValue::Absent)) => (
            RemoveOutcome {
                // Raced away between the addressing
                // read and the transaction: the goal
                // state holds.
                definition: RemoveDefinition::AlreadyApplied,
                selection: SelectionHalf::NotAttempted,
                credential: CredentialFate::NotApplicable,
                aftermath: None,
                pick_cleared: false,
                overrides_dropped: false,
                selector_cleared: false,
                selection_blocked: false,
                state_backup: commit.backup,
            },
            false,
        ),
        Err(StateTxError::Aborted(never)) => match never {},
        Err(StateTxError::Failed(e)) => (
            RemoveOutcome {
                definition: RemoveDefinition::Failed(ManageFailure::State(e)),
                selection: SelectionHalf::NotAttempted,
                credential: CredentialFate::NotApplicable,
                aftermath: None,
                pick_cleared: false,
                overrides_dropped: false,
                selector_cleared: false,
                selection_blocked: false,
                state_backup: None,
            },
            false,
        ),
    }
}

/// What a removal's state-side cleanup
/// transaction found and did.
#[derive(Default)]
struct CleanupFacts {
    pick_cleared: bool,
    overrides_dropped: bool,
    block_set: bool,
}

/// A file-home removal's state-side cleanup —
/// the pick clearing, the override drop, and the
/// requirement-4 selection block — as one
/// preference-class transaction computed from
/// the fresh state (the state-home removal
/// performs the same work inside its definition
/// transaction; the file home cannot, so it runs
/// here, and its half is reported distinctly).
/// `selector_named_it` is the definition
/// transaction's finding (the ai.toml selector
/// named the removed provider when it was
/// removed); the block's selectedness test also
/// reads the pick from the fresh state here, so
/// a retry judges by what still stands.
fn removal_cleanup_in_state(
    state_path: &Path,
    name: &str,
    selector_named_it: bool,
    profile_selected: bool,
    aftermath: &EffectiveAftermath,
) -> (SelectionHalf, CleanupFacts, Option<PathBuf>) {
    let opts = TransactOpts::new(PREF_DEADLINE);
    let result = aistate::transact_state_with(state_path, &opts, |fresh| {
        let pick_cleared = fresh.provider.as_deref() == Some(name);
        let overrides_dropped = fresh.models.iter().any(|(n, _)| n == name);
        let block_owed = matches!(
            aftermath,
            EffectiveAftermath::Promoted { .. }
                | EffectiveAftermath::DefaultRestored
                | EffectiveAftermath::NameVacated
        ) && (pick_cleared || selector_named_it || profile_selected);
        let mut blocked: Vec<BlockedSelection> = fresh
            
            .blocked
            .iter()
            .filter(|b| b.name != name)
            .cloned()
            .collect();
        if block_owed {
            blocked.push(BlockedSelection {
                name: name.to_string(),
                reason: blocked_reason(name, aftermath),
            });
        }
        let mut ops = Vec::new();
        if pick_cleared {
            ops.push(AiStateOp::SetAiProvider(None));
        }
        if overrides_dropped {
            ops.push(AiStateOp::RemoveAiModel {
                provider: name.to_string(),
            });
        }
        if blocked != fresh.blocked {
            ops.push(AiStateOp::SetAiBlocked(blocked));
        }
        Ok::<_, std::convert::Infallible>((
            ops,
            CleanupFacts {
                pick_cleared,
                overrides_dropped,
                block_set: block_owed,
            },
        ))
    });
    match result {
        Ok((commit, facts)) => (
            SelectionHalf::Landed {
                durability_uncertain: commit.durability_uncertain,
            },
            facts,
            commit.backup,
        ),
        Err(StateTxError::Aborted(never)) => match never {},
        Err(StateTxError::Failed(StateError::LockContended)) => {
            (SelectionHalf::Pending, CleanupFacts::default(), None)
        }
        Err(StateTxError::Failed(e)) => (
            SelectionHalf::Failed(e.to_string()),
            CleanupFacts::default(),
            None,
        ),
    }
}

/// A refusal raised inside the file-home
/// removal's span transaction.
enum FileRemoveRefusal {
    Unmanaged(String),
}

/// What the file-home removal's definition
/// transaction decided.
enum FileRemoveStep {
    Removed {
        aftermath: EffectiveAftermath,
        credential: CredentialFate,
        selector_cleared: bool,
        selector_named_it: bool,
        durability_uncertain: bool,
    },
    Absent,
    Failed(RemoveDefinition),
}

/// The file-home removal's definition
/// transaction: one strict, verified span
/// transaction on `ai.toml`. The span writer
/// removes the first effective entry under the
/// name; the aftermath and the credential fate
/// are computed inside the lock from the fresh
/// bytes and the fresh state fallbacks; and the
/// selector clearing — when the selector names
/// the removed provider — rides the same write,
/// so no intermediate state has the entry gone
/// under a selector that still names it (which
/// would silently point sends at whatever now
/// stands under the name).
fn file_remove_definition_tx(
    ai_path: &Path,
    state_path: &Path,
    name: &str,
) -> FileRemoveStep {
    let produced: std::rc::Rc<
        std::cell::RefCell<Option<(Vec<Provider>, Option<String>, FileRemoveStep)>>,
    > = std::rc::Rc::new(std::cell::RefCell::new(None));
    let opts = TransactOpts::new(STRICT_DEADLINE);
    let result = persist::transact_verified(
        ai_path,
        &opts,
        {
            let produced = produced.clone();
            move |current| -> Result<Option<String>, FileRemoveRefusal> {
                let Some(text) = current else {
                    *produced.borrow_mut() = Some((
                        Vec::new(),
                        None,
                        FileRemoveStep::Absent,
                    ));
                    return Ok(None);
                };
                let parsed = AiProviders::from_toml_str(text);
                let Some(pos) = parsed.list.iter().position(|p| p.name == name) else {
                    *produced.borrow_mut() = Some((
                        parsed.list.clone(),
                        parsed.preferred.clone(),
                        FileRemoveStep::Absent,
                    ));
                    return Ok(None);
                };
                let expected = parsed.list[pos].clone();
                let out_text = match spanwrite::span_remove(text, &expected) {
                    SpanVerdict::Applied(t) => t,
                    SpanVerdict::AlreadyApplied => {
                        *produced.borrow_mut() = Some((
                            parsed.list.clone(),
                            parsed.preferred.clone(),
                            FileRemoveStep::Absent,
                        ));
                        return Ok(None);
                    }
                    SpanVerdict::Unmanaged(reason) => {
                        return Err(FileRemoveRefusal::Unmanaged(reason));
                    }
                };
                let fallbacks = aistate::load_from_path(state_path).providers;
                let post_parsed = AiProviders::from_toml_str(&out_text);
                let pre = effective_list(&parsed, &fallbacks);
                let post = effective_list(&post_parsed, &fallbacks);
                let standing_home = if post_parsed.list.iter().any(|p| p.name == name) {
                    Home::AiToml
                } else {
                    Home::State
                };
                let default_restored = fallbacks.is_empty()
                    && post_parsed.list.len() == 1
                    && post_parsed.list[0] == Provider::default_openrouter();
                let aftermath =
                    aftermath_core(&pre, &post, &expected, standing_home, default_restored);
                let fate = credential_fate(
                    &post_parsed.list,
                    &fallbacks,
                    &added_from_provider(&expected),
                );
                // The selector clearing rides
                // this write (see the fn doc).
                let selector_named_it = parsed.preferred.as_deref() == Some(name);
                let mut selector_cleared = false;
                let mut final_text = out_text;
                if selector_named_it {
                    match spanwrite::span_clear_selector(&final_text) {
                        SelectorVerdict::Applied(t2) => {
                            final_text = t2;
                            selector_cleared = true;
                        }
                        SelectorVerdict::NotPresent | SelectorVerdict::AlreadyCurrent => {}
                        SelectorVerdict::Unmanaged(reason) => {
                            return Err(FileRemoveRefusal::Unmanaged(reason));
                        }
                    }
                }
                let after = AiProviders::from_toml_str(&final_text);
                *produced.borrow_mut() = Some((
                    after.list.clone(),
                    after.preferred.clone(),
                    FileRemoveStep::Removed {
                        aftermath,
                        credential: fate,
                        selector_cleared,
                        selector_named_it,
                        durability_uncertain: false,
                    },
                ));
                Ok(Some(final_text))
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
    let take_step = |produced: &std::rc::Rc<
        std::cell::RefCell<Option<(Vec<Provider>, Option<String>, FileRemoveStep)>>,
    >| produced.borrow_mut().take().map(|(_, _, step)| step);
    match result {
        Ok(VerifiedOutcome::Verified) => take_step(&produced)
            .unwrap_or(FileRemoveStep::Failed(RemoveDefinition::Failed(
                ManageFailure::Append(AppendFailure::PreCommit(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    "the removal transaction committed without a verdict",
                ))),
            ))),
        Ok(VerifiedOutcome::Unchanged) => FileRemoveStep::Absent,
        Ok(VerifiedOutcome::Unconfirmed) => match take_step(&produced) {
            Some(FileRemoveStep::Removed {
                aftermath,
                credential,
                selector_cleared,
                selector_named_it,
                ..
            }) => FileRemoveStep::Removed {
                aftermath,
                credential,
                selector_cleared,
                selector_named_it,
                durability_uncertain: true,
            },
            other => other.unwrap_or(FileRemoveStep::Absent),
        },
        Err(PersistError::PostCommitDurability(_)) => match take_step(&produced) {
            Some(FileRemoveStep::Removed {
                aftermath,
                credential,
                selector_cleared,
                selector_named_it,
                ..
            }) => FileRemoveStep::Removed {
                aftermath,
                credential,
                selector_cleared,
                selector_named_it,
                durability_uncertain: true,
            },
            _ => FileRemoveStep::Failed(RemoveDefinition::Failed(ManageFailure::Append(
                AppendFailure::PreCommit(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    "the removal transaction committed without a verdict",
                )),
            ))),
        },
        Err(PersistError::Aborted(FileRemoveRefusal::Unmanaged(reason))) => {
            FileRemoveStep::Failed(RemoveDefinition::Unmanaged {
                home: Home::AiToml,
                reason,
            })
        }
        Err(PersistError::MalformedContent) => {
            FileRemoveStep::Failed(RemoveDefinition::Unmanaged {
                home: Home::AiToml,
                reason: "ai.toml is not valid UTF-8 text — its spans cannot be proven"
                    .to_string(),
            })
        }
        Err(PersistError::LockUnavailable(e)) => FileRemoveStep::Failed(
            RemoveDefinition::Failed(ManageFailure::Append(AppendFailure::LockUnavailable(e))),
        ),
        Err(PersistError::LockContended) => FileRemoveStep::Failed(RemoveDefinition::Failed(
            ManageFailure::Append(AppendFailure::LockContended),
        )),
        Err(PersistError::ReadFailed(e)) => FileRemoveStep::Failed(RemoveDefinition::Failed(
            ManageFailure::Append(AppendFailure::ReadFailed(e)),
        )),
        Err(PersistError::PreCommit(e)) => FileRemoveStep::Failed(RemoveDefinition::Failed(
            ManageFailure::Append(AppendFailure::PreCommit(e)),
        )),
    }
}

/// The file-home removal (A6f-3): the span
/// definition transaction, then the state-side
/// cleanup as the selection half. When the
/// definition is already absent, this is also
/// the owed-selection re-attempt route (shared
/// by both homes' retries): if a previous call's
/// cleanup or selector phase is still owed —
/// judged on fresh reads, never assumed — it is
/// completed here and the outcome reports
/// already-applied with the completed half;
/// with nothing owed, the plain already-applied
/// outcome stands.
fn remove_from_file(ai_path: &Path, state_path: &Path, name: &str) -> RemoveOutcome {
    let plain_absent = |state_backup: Option<PathBuf>| RemoveOutcome {
        definition: RemoveDefinition::AlreadyApplied,
        selection: SelectionHalf::NotAttempted,
        credential: CredentialFate::NotApplicable,
        aftermath: None,
        pick_cleared: false,
        overrides_dropped: false,
        selector_cleared: false,
        selection_blocked: false,
        state_backup,
    };
    match file_remove_definition_tx(ai_path, state_path, name) {
        FileRemoveStep::Removed {
            aftermath,
            credential,
            selector_cleared,
            selector_named_it,
            durability_uncertain,
        } => {
            let profile_selected = super::profiles_selecting(ai_path, name);
            let (selection, facts, backup) = removal_cleanup_in_state(
                state_path,
                name,
                selector_named_it,
                profile_selected,
                &aftermath,
            );
            RemoveOutcome {
                definition: RemoveDefinition::Removed {
                    home: Home::AiToml,
                    durability_uncertain,
                },
                selection,
                credential,
                aftermath: Some(aftermath),
                pick_cleared: facts.pick_cleared,
                overrides_dropped: facts.overrides_dropped,
                selector_cleared,
                selection_blocked: facts.block_set,
                state_backup: backup,
            }
        }
        FileRemoveStep::Failed(definition) => RemoveOutcome {
            definition,
            selection: SelectionHalf::NotAttempted,
            credential: CredentialFate::NotApplicable,
            aftermath: None,
            pick_cleared: false,
            overrides_dropped: false,
            selector_cleared: false,
            selection_blocked: false,
            state_backup: None,
        },
        FileRemoveStep::Absent => {
            // Judge what is still owed on fresh
            // reads: the pick or an override still
            // naming the provider, a selector
            // still naming it (with the removal's
            // signature — nothing the selector
            // could have meant still stands, or a
            // block records that it landed), or a
            // block the cleanup still owes.
            let file = AiProviders::load_from(ai_path);
            let state_now = aistate::load_from_path(state_path);
            let selector_named_it = file.preferred.as_deref() == Some(name);
            let effective = effective_list(&file, &state_now.providers);
            // The aftermath as it now stands,
            // judged directly over the current
            // effective list (what a landed
            // removal left behind).
            let aftermath_now = if let Some(standing) =
                effective.iter().find(|p| p.name == name)
            {
                EffectiveAftermath::Promoted {
                    name: name.to_string(),
                    home: if file.list.iter().any(|p| p.name == name) {
                        Home::AiToml
                    } else {
                        Home::State
                    },
                    base_url: standing.base_url.clone(),
                }
            } else if effective.len() == 1 && effective[0] == Provider::default_openrouter() {
                EffectiveAftermath::DefaultRestored
            } else {
                EffectiveAftermath::NameVacated
            };
            let block_exists = state_now.blocked.iter().any(|b| b.name == name);
            let blockable = matches!(
                aftermath_now,
                EffectiveAftermath::Promoted { .. }
                    | EffectiveAftermath::DefaultRestored
                    | EffectiveAftermath::NameVacated
            );
            let profile_selected = super::profiles_selecting(ai_path, name);
            let cleanup_owed = state_now.provider.as_deref() == Some(name)
                || state_now.models.iter().any(|(n, _)| n == name)
                || (blockable
                    && (state_now.provider.as_deref() == Some(name)
                        || selector_named_it
                        || profile_selected)
                    && !block_exists);
            let selector_owed = selector_named_it
                && !file.list.iter().any(|p| p.name == name)
                && (aftermath_now == EffectiveAftermath::NameVacated
                    || aftermath_now == EffectiveAftermath::DefaultRestored
                    || block_exists);
            if !cleanup_owed && !selector_owed {
                return plain_absent(None);
            }
            let (mut selection, facts, backup) = if cleanup_owed {
                removal_cleanup_in_state(
                    state_path,
                    name,
                    selector_named_it,
                    profile_selected,
                    &aftermath_now,
                )
            } else {
                (
                    SelectionHalf::NotAttempted,
                    CleanupFacts::default(),
                    None,
                )
            };
            let mut selector_cleared = false;
            if selector_owed {
                let clear = clear_selector(ai_path);
                if matches!(clear, SelectorClear::Cleared { .. }) {
                    selector_cleared = true;
                }
                if let Some(half) = clear.half() {
                    let base = match selection {
                        SelectionHalf::NotApplicable => SelectionHalf::NotAttempted,
                        ref other => other.clone(),
                    };
                    selection = combine_selection(base, half);
                }
            }
            RemoveOutcome {
                definition: RemoveDefinition::AlreadyApplied,
                selection,
                credential: CredentialFate::NotApplicable,
                aftermath: None,
                pick_cleared: facts.pick_cleared,
                overrides_dropped: facts.overrides_dropped,
                selector_cleared,
                selection_blocked: facts.block_set,
                state_backup: backup,
            }
        }
    }
}

//! Provider management (A6f-2): the operations a
//! host performs on provider *definitions* — add,
//! edit, remove, rename — as opposed to the
//! per-send resolution the engine performs over
//! them. This layer is shared by every host (the
//! editor's panel adopts it in A6g; a standalone
//! host in A6h) the way the A6b extraction made
//! resolution shared: one implementation of the
//! rules, hosts differ only in presentation.
//!
//! It lived at the host crate's level, outside
//! the engine, for one structural reason: a
//! definition lives in one of two homes —
//! `ai.toml` (the engine's config file) or the
//! `state.toml` fallback list (the state layer's
//! file) — and an operation must be able to write
//! either, while the engine boundary could not
//! reach back into the host crate. The state
//! decision (A7 plan §3) dissolved that reason:
//! the AI slice of the state file is this
//! crate's own [`crate::aistate`], so at A7d this
//! layer joined gev-ai beside the engine it
//! composes. The composition point is still
//! here.
//!
//! The rules this layer owns (the A6f brief and
//! the ratified A6f-1 decisions):
//!
//! - **Validation lives here, inside the
//!   transaction.** Duplicate-name validation is
//!   evaluated against fresh bytes inside the
//!   write's own lock, against the *effective*
//!   list — both homes — read at the decision
//!   point. Names conflict case-insensitively
//!   (OD-1 = I-3: the merge itself stays
//!   case-sensitive; management is stricter than
//!   the merge, never looser). The low-level
//!   append keeps its characterized
//!   no-name-check behavior; the management add
//!   composes it with this validation in one
//!   gate closure.
//! - **One management lock, acquired first
//!   (A6f-3).** A6f-2 characterized a cross-home
//!   window: each transaction validated against
//!   its own home's fresh bytes plus a fresh
//!   read of the other home, so two simultaneous
//!   same-name adds aimed at *different* homes
//!   could both pass validation and land a
//!   cross-home duplicate. The A6f-3 assessment
//!   (recorded in `docs/archive/checkpoints/A6F3-RECOVERY.md`) adopted a
//!   single advisory lock that closes it: every
//!   public operation in this module acquires
//!   the management lock — a dedicated target in
//!   the configuration directory, never either
//!   file's own sidecar — *first*, bounded by
//!   the strict deadline, with contention and
//!   unavailability as typed failures
//!   ([`ManageFailure::ManagementLockContended`]
//!   / `ManagementLockUnavailable`). Beneath it,
//!   an operation's file transactions run
//!   strictly sequentially — never more than
//!   one file lock held at a time, and no file
//!   lock is ever held while acquiring the
//!   management lock — so no lock-ordering cycle
//!   can exist; no public operation calls
//!   another, so the (non-re-entrant) lock is
//!   never re-taken. The lock is advisory: it
//!   binds management operations (and the
//!   credential policy's participants, below),
//!   not external editors of the files, whose
//!   writes the fresh-read discipline inside
//!   each transaction continues to absorb. The
//!   child-process race tests pin exactly-one-
//!   lands within a home and — new in A6f-3 —
//!   across homes.
//! - **Credential concurrency policy (A6f-3).**
//!   Reference-affecting operations — anything
//!   that creates or deletes the association
//!   between a provider definition and a stored
//!   credential — run under the same management
//!   lock. In this module that is automatic:
//!   the reference-changing edits and the
//!   removals that compute a credential fate
//!   are public operations here. The join point
//!   for work outside this module (the
//!   credential store's setup surface, a future
//!   stage) is [`acquire_management_lock`]: it
//!   takes the same lock, under the same
//!   deadline and typed contention outcomes,
//!   around its reference-affecting section.
//!   There is one policy, not per-operation
//!   improvisation.
//! - **Strict posture for definitions.** Every
//!   definition write uses the strict (2-second)
//!   deadline; a persistence failure is a typed
//!   failure outcome, never folded into a
//!   success-shaped one and never silently
//!   converted into a fallback write. Selection
//!   writes (the active-provider pick, model
//!   overrides) are the preference class, and
//!   their half of an outcome is reported
//!   distinctly from the definition half —
//!   including when it is still pending.
//! - **Removal discloses.** A removal's outcome
//!   names what becomes effective under the
//!   removed provider's name — a promoted
//!   shadowed definition (with its endpoint), or
//!   the restored built-in default — and reports
//!   the removed credential reference's fate
//!   (still referenced / orphaned) without ever
//!   deleting the credential itself (D7).
//! - **Auth discipline (A6d).** Auth edits are
//!   interpreted by `interpret_auth` inside the
//!   transaction; no edit silently changes a
//!   provider's method, `stored` requires a
//!   non-empty credential reference, and a
//!   `base_url` change on a stored provider is
//!   reported as the origin-rebinding fact it
//!   is (A6f does not re-bind).
//! - **No secrets.** No operation takes a secret
//!   value as an argument, and no outcome or
//!   structure here carries one — credential
//!   *references* only.
//!
//! Stage shape: `add_provider` covers both
//! homes (A6f-2). Since A6f-3, `edit_provider`
//! and `remove_provider` are full for both
//! homes (the state home through its
//! transaction renderer, the `ai.toml` home
//! through the span writer), and every public
//! operation runs under the management lock.
//! Rename is the `new_name` field of an edit,
//! with the pick/override migration the brief
//! mandates (OD-3), the `ai.toml` selector
//! migration (see [`edit_provider`]), and the
//! removal-time selector handling and selection
//! blocks (see [`remove_provider`]).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::client::{
    self, AiProviders, AppendFailure, AuthMethod, CredentialError, CredentialStore, Provider,
};
use crate::persist::{self, PersistError, TransactOpts, VerifiedOutcome};
use crate::spanwrite::{self, SelectorVerdict, SpanVerdict};
use crate::aistate::{self, AddedProvider, AiStateOp, BlockedSelection, StateError, StateTxError};

/// The strict deadline for definition writes:
/// the persistence classes' management deadline
/// (the append's and the panel's strict writes
/// use the same 2 seconds).
const STRICT_DEADLINE: Duration = Duration::from_secs(2);
/// The preference-class deadline for a selection
/// write that rides separately from its
/// definition write (the panel's pick writes use
/// the same 100 ms: a pick that cannot land at
/// once is pending, not failed).
const PREF_DEADLINE: Duration = Duration::from_millis(100);

/// The management lock's target: a dedicated
/// file name in the configuration directory
/// (`ai.toml`'s parent — both homes live there),
/// never either managed file itself: an
/// operation's inner transactions take the
/// files' own sidecars, and re-taking one of
/// those here would self-deadlock. Only the
/// target's sidecar (`gev-management.lock`) is
/// ever created; the target itself never exists.
fn management_lock_target(ai_path: &Path) -> PathBuf {
    match ai_path.parent() {
        Some(parent) => parent.join("gev-management"),
        None => PathBuf::from("gev-management"),
    }
}

/// A held management lock (A6f-3): the advisory
/// lock that serializes management operations
/// across both provider homes. Held for the
/// whole of one public operation in this module;
/// released when it drops. See the module doc
/// for the discipline (acquired first, file
/// locks only beneath it, never two at once).
pub struct ManagementLock {
    _guard: persist::LockGuard,
}

/// Acquire the management lock, bounded by the
/// strict deadline: contention past it and an
/// unopenable sidecar are the typed
/// [`ManageFailure`] lock outcomes, with nothing
/// written.
///
/// This is also the **join point of the
/// credential concurrency policy** (see the
/// module doc): an operation outside this
/// module that creates or deletes the
/// association between a provider definition
/// and a stored credential — the credential
/// store's setup surface, when it lands — calls
/// this first and holds the lock across its
/// reference-affecting section, so it serializes
/// against the definition operations here
/// exactly as they serialize against each other.
pub fn acquire_management_lock(ai_path: &Path) -> Result<ManagementLock, ManageFailure> {
    match persist::acquire_lock_guard(&management_lock_target(ai_path), STRICT_DEADLINE) {
        Ok(guard) => Ok(ManagementLock { _guard: guard }),
        Err(PersistError::LockContended) => Err(ManageFailure::ManagementLockContended),
        Err(PersistError::LockUnavailable(e)) => {
            Err(ManageFailure::ManagementLockUnavailable(e))
        }
        Err(PersistError::PreCommit(e)) => Err(ManageFailure::ManagementLockUnavailable(e)),
        Err(e) => Err(ManageFailure::ManagementLockUnavailable(std::io::Error::new(
            std::io::ErrorKind::Other,
            e.to_string(),
        ))),
    }
}

/// Which file holds a provider definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Home {
    /// `ai.toml`, the engine's config file.
    AiToml,
    /// The `state.toml` fallback list.
    State,
}

impl std::fmt::Display for Home {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Home::AiToml => write!(f, "ai.toml"),
            Home::State => write!(f, "state.toml"),
        }
    }
}

/// A management validation refusal: the
/// operation was understood and refused on the
/// definition's merits, before (or inside) its
/// transaction. Distinct from a persistence
/// failure ([`ManageFailure`]) — nothing about
/// the store is broken; the request itself is
/// not admissible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationFailure {
    /// The provider name is empty (after
    /// trimming).
    EmptyName,
    /// The endpoint is empty (after trimming).
    EmptyBaseUrl,
    /// The `stored` method requires a non-empty
    /// credential reference.
    StoredWithoutCredential,
    /// An explicit `auth` value `interpret_auth`
    /// rejects; the reason is its own wording.
    InvalidAuth(String),
    /// A provider with this name (compared
    /// case-insensitively) already exists in the
    /// effective list; `existing_home` says
    /// which home holds the conflicting
    /// definition.
    DuplicateName {
        name: String,
        existing_home: Home,
    },
}

impl std::fmt::Display for ValidationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ValidationFailure::EmptyName => write!(f, "the provider name is empty"),
            ValidationFailure::EmptyBaseUrl => write!(f, "the provider endpoint is empty"),
            ValidationFailure::StoredWithoutCredential => {
                write!(f, "auth = \"stored\" requires a credential reference")
            }
            ValidationFailure::InvalidAuth(reason) => write!(f, "{reason}"),
            ValidationFailure::DuplicateName {
                name,
                existing_home,
            } => write!(
                f,
                "a provider named \"{name}\" already exists (in {existing_home})"
            ),
        }
    }
}

/// A persistence failure under a management
/// operation: the write itself failed, in one
/// of the two homes' established taxonomies.
/// Never folded into a success-shaped outcome.
#[derive(Debug)]
pub enum ManageFailure {
    Append(AppendFailure),
    State(StateError),
    /// The management lock (A6f-3) was held by
    /// another management operation past the
    /// strict deadline. Nothing was written; the
    /// retryable failure class.
    ManagementLockContended,
    /// The management lock's sidecar file could
    /// not be opened or created. Nothing was
    /// written.
    ManagementLockUnavailable(std::io::Error),
}

impl std::fmt::Display for ManageFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ManageFailure::Append(e) => write!(f, "{e}"),
            ManageFailure::State(e) => write!(f, "{e}"),
            ManageFailure::ManagementLockContended => {
                write!(f, "another gev process is managing providers")
            }
            ManageFailure::ManagementLockUnavailable(e) => {
                write!(f, "the provider-management lock could not be opened: {e}")
            }
        }
    }
}

/// The selection half of a management outcome:
/// what happened to the *selection* state (the
/// active-provider pick, the per-provider model
/// overrides) as distinct from the definition.
/// Reported separately whenever the two halves
/// can diverge (§7): a landed definition with a
/// pending pick is a different fact from a full
/// success, and an outcome never reports an
/// undifferentiated success for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectionHalf {
    /// The operation has no selection component
    /// (an edit that is not a rename).
    NotApplicable,
    /// The selection half did not run in this
    /// call — the definition half was refused or
    /// failed first, or (a re-attempt's reading)
    /// it had nothing to do.
    NotAttempted,
    /// The selection state landed (in the same
    /// transaction as the definition when they
    /// share a file; in its own preference-class
    /// transaction otherwise).
    Landed {
        /// The selection write committed but its
        /// durability confirmation failed — it
        /// **is** the file, flagged as the
        /// committed-with-uncertainty rule
        /// requires.
        durability_uncertain: bool,
    },
    /// The selection write did not land
    /// (contention at the preference deadline).
    /// It is still owed: the definition half is
    /// in effect without it, and the host
    /// retries or re-issues the operation (the
    /// definition half then resolves as
    /// already-committed and the selection half
    /// is attempted again).
    Pending,
    /// The selection write failed outright; the
    /// reason is the state layer's own wording.
    /// The definition half stands as reported.
    Failed(String),
}

// ---- Shared helpers ----

/// The same definition in the engine's shape:
/// the A7e conversion on the state type itself
/// (`From<&AddedProvider> for Provider`, in
/// `aistate`), kept under this name for the
/// management layer's many call sites.
fn provider_from_added(p: &AddedProvider) -> Provider {
    Provider::from(p)
}

/// The same definition in the state file's
/// shape.
fn added_from_provider(p: &Provider) -> AddedProvider {
    AddedProvider {
        name: p.name.clone(),
        base_url: p.base_url.clone(),
        model: p.model.clone(),
        api_key_env: p.api_key_env.clone(),
        auth: p.auth,
        credential: p.credential.clone(),
        // No preserved unknowns: this conversion
        // only ever mints a NEW state entry (an
        // add, or a validation shape). An edit of
        // an existing entry goes through
        // `apply_edit`, which clones the entry —
        // cargo included.
        unknown: Vec::new(),
    }
}

/// Trim a definition's fields the way both
/// parsers do (and strip the endpoint's
/// trailing slashes), so a definition means the
/// same thing whichever home it lands in.
fn normalized(provider: &Provider) -> Provider {
    Provider {
        name: provider.name.trim().to_string(),
        base_url: provider
            .base_url
            .trim()
            .trim_end_matches('/')
            .to_string(),
        model: provider.model.trim().to_string(),
        api_key_env: provider.api_key_env.trim().to_string(),
        auth: provider.auth,
        credential: provider.credential.trim().to_string(),
    }
}

/// The input-only validation of a whole new
/// definition (the checks that do not depend on
/// file state; the duplicate check is separate
/// because it must run inside the transaction).
fn validate_new(provider: &Provider) -> Option<ValidationFailure> {
    if provider.name.is_empty() {
        return Some(ValidationFailure::EmptyName);
    }
    if provider.base_url.is_empty() {
        return Some(ValidationFailure::EmptyBaseUrl);
    }
    if provider.auth == AuthMethod::Stored && provider.credential.is_empty() {
        return Some(ValidationFailure::StoredWithoutCredential);
    }
    None
}

/// Does `name` conflict (case-insensitively,
/// OD-1) with a definition in either home's raw
/// list? The lists are the homes' *own*
/// definitions, not the merged effective list:
/// a shadowed definition still owns its name —
/// the merge hides it, but a second definition
/// under its name would be a duplicate the
/// operation must not create. `exclude_idx`
/// exempts the state entry being edited (by its
/// position in the fresh list); a file entry is
/// never the target of an A6f-2 edit, so the
/// file list needs no exemption.
fn name_conflict(
    file_list: &[Provider],
    fallbacks: &[AddedProvider],
    name: &str,
    exclude_idx: Option<usize>,
) -> Option<Home> {
    if file_list
        .iter()
        .any(|p| p.name.eq_ignore_ascii_case(name))
    {
        return Some(Home::AiToml);
    }
    if fallbacks.iter().enumerate().any(|(i, p)| {
        Some(i) != exclude_idx && p.name.eq_ignore_ascii_case(name)
    }) {
        return Some(Home::State);
    }
    None
}

/// The effective provider list for a pair of
/// homes read fresh: the file's set merged with
/// the state fallbacks under the one merge
/// implementation.
fn effective_list(file: &AiProviders, fallbacks: &[AddedProvider]) -> Vec<Provider> {
    let fb: Vec<Provider> = fallbacks.iter().map(provider_from_added).collect();
    file.merged_with_fallbacks(&fb).list
}

/// Combine two attempted selection halves into
/// the weaker verdict (the §7 rule: an outcome
/// reports the worst of what its parts did).
/// `NotApplicable` / `NotAttempted` contribute
/// nothing when the other half attempted.
fn combine_selection(a: SelectionHalf, b: SelectionHalf) -> SelectionHalf {
    fn rank(h: &SelectionHalf) -> u8 {
        match h {
            SelectionHalf::Failed(_) => 5,
            SelectionHalf::Pending => 4,
            SelectionHalf::Landed {
                durability_uncertain: true,
            } => 3,
            SelectionHalf::Landed {
                durability_uncertain: false,
            } => 2,
            SelectionHalf::NotAttempted => 1,
            SelectionHalf::NotApplicable => 0,
        }
    }
    if rank(&a) >= rank(&b) {
        a
    } else {
        b
    }
}

/// What the ai.toml selector migration did, as
/// a phase of a rename (A6f-3, carried
/// requirement 3).
enum SelectorMigration {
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
    fn half(&self) -> Option<SelectionHalf> {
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
    fn migrated(&self) -> bool {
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
fn migrate_selector(ai_path: &Path, old: &str, new: &str) -> SelectorMigration {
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
fn blocked_reason(name: &str, aftermath: &EffectiveAftermath) -> String {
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
enum SelectorClear {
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
    fn half(&self) -> Option<SelectionHalf> {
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
fn clear_selector(ai_path: &Path) -> SelectorClear {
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
fn clear_block_in_state(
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
fn rename_selection_in_state(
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
fn activate(state_path: &Path, name: &str) -> (SelectionHalf, Option<PathBuf>) {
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
enum StateRefusal {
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

/// Lift ONLY the named provider's removal block,
/// computed from the fresh slice inside the
/// transaction: the profile-scoped add's whole
/// state accompaniment.
fn lift_block_for(state_path: &Path, name: &str) -> (SelectionHalf, Option<PathBuf>) {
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
        (combine_selection(half, selector_half), backup)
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
        ) && (pick_cleared || selector_named);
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
        ) && (pick_cleared || selector_named_it);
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
    let mut take_step = |produced: &std::rc::Rc<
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
            let (selection, facts, backup) =
                removal_cleanup_in_state(state_path, name, selector_named_it, &aftermath);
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
            let cleanup_owed = state_now.provider.as_deref() == Some(name)
                || state_now.models.iter().any(|(n, _)| n == name)
                || (blockable
                    && (state_now.provider.as_deref() == Some(name) || selector_named_it)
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
                removal_cleanup_in_state(state_path, name, selector_named_it, &aftermath_now)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{CredentialEnvelope, StoreError};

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
}

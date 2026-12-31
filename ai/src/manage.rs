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
//! blocks (see [`remove_provider`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::client::{AiProviders, AppendFailure, AuthMethod, Provider};
use crate::persist::{self, PersistError};
use crate::aistate::{AddedProvider, StateError};

mod add;
mod credentials;
mod edit;
mod remove;
mod selection;

#[cfg(test)]
mod tests;

// Re-exports keep every existing `manage::X` path valid.
pub use self::add::*;
pub use self::credentials::*;
pub use self::edit::*;
pub use self::remove::*;
pub use self::selection::*;

/// Migrate every readable profile that names `old` as its provider to
/// `new`, using the ordinary profile editor so formatting, comments and
/// validation follow the shared path. Runs under the management lock.
pub(super) fn migrate_profile_selections(
    ai_path: &Path,
    old: &str,
    new: &str,
) -> SelectionHalf {
    let Some(dir) = ai_path.parent().map(|parent| parent.join("profiles")) else {
        return SelectionHalf::NotApplicable;
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return SelectionHalf::NotApplicable;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(profile) = crate::profile::parse_profile(stem, &text) {
            if profile.provider.as_deref() == Some(old) {
                names.push(stem.to_string());
            }
        }
    }
    if names.is_empty() {
        return SelectionHalf::NotApplicable;
    }
    for name in names {
        let changes = crate::profile::ProfileChanges {
            provider: Some(Some(new.to_string())),
            ..crate::profile::ProfileChanges::default()
        };
        if let Err(e) = crate::profile::update_profile(&dir, &name, &changes) {
            return SelectionHalf::Failed(e.to_string());
        }
    }
    SelectionHalf::Landed {
        durability_uncertain: false,
    }
}

/// Whether any readable profile selects `name` as its provider.
/// Read directly from the profile files (no migration or transaction) so
/// removal logic can run inside its own file transactions.
pub(super) fn profiles_selecting(ai_path: &Path, name: &str) -> bool {
    let Some(dir) = ai_path.parent().map(|parent| parent.join("profiles")) else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(profile) = crate::profile::parse_profile(stem, &text) {
            if profile.provider.as_deref() == Some(name) {
                return true;
            }
        }
    }
    false
}

/// The strict deadline for definition writes:
/// the persistence classes' management deadline
/// (the append's and the panel's strict writes
/// use the same 2 seconds).
pub(super) const STRICT_DEADLINE: Duration = Duration::from_secs(2);
/// The preference-class deadline for a selection
/// write that rides separately from its
/// definition write (the panel's pick writes use
/// the same 100 ms: a pick that cannot land at
/// once is pending, not failed).
pub(super) const PREF_DEADLINE: Duration = Duration::from_millis(100);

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
pub(super) fn provider_from_added(p: &AddedProvider) -> Provider {
    Provider::from(p)
}

/// The same definition in the state file's
/// shape.
pub(super) fn added_from_provider(p: &Provider) -> AddedProvider {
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
pub(super) fn normalized(provider: &Provider) -> Provider {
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
pub(super) fn validate_new(provider: &Provider) -> Option<ValidationFailure> {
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
pub(super) fn name_conflict(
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
pub(super) fn effective_list(file: &AiProviders, fallbacks: &[AddedProvider]) -> Vec<Provider> {
    let fb: Vec<Provider> = fallbacks.iter().map(provider_from_added).collect();
    file.merged_with_fallbacks(&fb).list
}

/// Combine two attempted selection halves into
/// the weaker verdict (the §7 rule: an outcome
/// reports the worst of what its parts did).
/// `NotApplicable` / `NotAttempted` contribute
/// nothing when the other half attempted.
pub(super) fn combine_selection(a: SelectionHalf, b: SelectionHalf) -> SelectionHalf {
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

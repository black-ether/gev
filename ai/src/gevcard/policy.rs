//! gevcard storage policy (A6e-E3): the
//! `[gevcard]` table in `ai.toml` — parsing,
//! resolution, persistence — and the first-time
//! credential setup flow that ties a verified
//! store to the persisted policy pointer.
//!
//! **E3 scope, stated plainly:** the policy
//! surface is real and the setup flow below can
//! store a credential and persist the pointer,
//! but the resolver still installs **no live
//! backend** — `stored` providers continue to
//! refuse as `StoreUnavailable` until E4 wires
//! resolution to the persisted policy. No editor
//! forms, no management operations (A6f), and
//! no migration functionality live here.
//!
//! **E4 completes the wiring:** [`installed_store`]
//! builds the backend this policy selects and
//! hosts install it in the engine's resolver;
//! `stored` resolution then reads envelopes
//! through the selected backend, under origin
//! binding and the HTTPS rule
//! (`super::super::client::resolve_key_live`).
//!
//! ## The policy and the pointer
//!
//! The `[gevcard]` table carries two keys:
//!
//! - `storage` — the user's policy: `"auto"`,
//!   `"keyring"` or `"file"`. Absent (no table,
//!   or no key) means `"auto"`.
//! - `backend` — the persisted pointer: the
//!   concrete backend (`"keyring"` or `"file"`)
//!   the first verified store landed in, written
//!   by [`persist_backend`] only after that store
//!   verifies. Absent until then.
//!
//! An unrecognized value for either key is an
//! explicit configuration error ([`PolicyError`])
//! at parse, at resolution and at setup — never
//! a silent choice of `file`, and never a silent
//! derivation around it (the A6d `auth`
//! discipline, applied to policy).
//!
//! Resolution ([`GevcardPolicy::effective_backend`]):
//! a persisted pointer governs — later
//! resolutions use the recorded backend, and its
//! unavailability is `StoreUnavailable`, never a
//! re-resolution and never a downgrade. An
//! explicit `keyring`/`file` policy that
//! *disagrees* with the persisted pointer is a
//! configuration error, not a switch: managed
//! backend switching is not exposed in E3
//! (migration is deferred), so a disagreement
//! can only come from a hand edit, and it
//! surfaces as an error naming both values
//! rather than silently stranding the
//! credentials the pointer records.
//!
//! ## Plaintext consent
//!
//! The file backend is plaintext at rest, and
//! selecting it requires an explicit consent
//! signal in the API shape: [`PlaintextConsent`]
//! is a required parameter of the setup flow,
//! and a fresh put into the file backend happens
//! only with [`PlaintextConsent::Approved`].
//! `auto` therefore never lands on `file`
//! without it. Two things do **not** need fresh
//! consent, because neither creates plaintext
//! storage: recovering a credential that already
//! sits in the file backend (a retry completing
//! an earlier, consented setup), and replacing
//! nothing at all. An explicit `storage =
//! "file"` in the user's own file is their
//! selection of the backend; the consent signal
//! is still required at the operation, because
//! the API does not treat a config value as a
//! substitute for the caller's approval to write
//! a secret to disk.
//!
//! ## Setup ordering and partial success
//!
//! Credential storage and configuration are
//! separate stores with no cross-store
//! transaction, so the flow's ordering is
//! specified, not emergent:
//!
//! 1. The credential is stored (verified) FIRST.
//!    A store failure stops the flow before any
//!    configuration write — a dangling reference
//!    is then reachable only by hand-editing,
//!    and its resolution reports
//!    `CredentialAbsent`, never keyless operation
//!    (the A6d resolver's standing behavior).
//! 2. The policy pointer is persisted SECOND,
//!    and only after the store verifies. If the
//!    pointer write fails, the outcome is
//!    [`SetupOutcome::Partial`]: the credential
//!    half is named in the report (backend +
//!    identifier — the orphan is enumerable by
//!    exactly that handle), the failure is
//!    named, and **nothing is rolled back** —
//!    the failure path never deletes a stored
//!    credential.
//! 3. A retry recovers: before any fresh choice,
//!    the flow probes for the credential. Finding
//!    it (in the effective backend, or — under an
//!    unresolved `auto` — in either backend)
//!    makes the retry re-attempt only the pointer
//!    write, with no second put: no duplicate
//!    copies in any backend. (A probe establishes
//!    existence only when it *succeeds*; a store
//!    that cannot answer a get cannot be
//!    recovered from in this operation, and a
//!    copy left inside an unanswering store is
//!    an orphan of the same class — enumerable
//!    when the store answers again, never
//!    silently deleted.) Finding the credential
//!    in **both** backends under an unresolved
//!    `auto` refuses as
//!    [`SetupRefusal::DuplicateAcrossBackends`]:
//!    the flow does not guess which copy governs.
//!
//! Under an explicit or persisted backend, only
//! that backend is probed and targeted — the
//! policy names the store. A copy in the other
//! backend under an explicit policy is a
//! pre-existing orphan the flow leaves untouched.
//!
//! `auto`'s fresh choice (no pointer, no
//! existing copy): the keyring candidate is
//! usable only if it is present, reports
//! [`KeyringPersistence::Persistent`] (a
//! session-scoped or process-only store is
//! never presented as persistent storage — the
//! E2 rule), and answers a probe of the
//! credential id with `Absent` (a store proven
//! responsive). Any other probe result makes it
//! unusable for this choice, and the choice
//! falls to the file candidate — with consent,
//! or not at all. Once a candidate is chosen and
//! its put is attempted, a put failure is final
//! for the operation (no second-guessing a
//! reached store by writing plaintext instead);
//! a retry re-runs the choice.
//!
//! ## The provider composition
//!
//! [`setup_stored_provider`] composes the
//! credential setup with the provider-definition
//! append (the A6c-3 append, gate and all): the
//! credential half lands first, the definition
//! second. A definition failure is the second
//! half of the partial-success matrix — the
//! stored credential is an orphan, enumerable by
//! its identifier in the report, reusable by a
//! retry (which finds it already stored and
//! re-attempts only the writes that did not
//! land), and never silently deleted. Whether a
//! refused definition falls back to `state.toml`
//! is the caller's decision, exactly as with the
//! bare append — this flow reports, it does not
//! fall back on its own.
//!
//! ## The pointer write's discipline
//!
//! [`persist_backend`] rides the A6c strict
//! transaction class (2-second lock deadline,
//! atomic replace, in-lock verification). It is
//! deliberately **not** a general TOML writer:
//! it locates the `[gevcard]` table by the same
//! exact header spelling the append gate admits
//! (the shared matcher in `client`), inserts the
//! `backend` line directly under the header, or
//! creates the table in the file's leading
//! region (before the first header of any kind —
//! the position that keeps the file
//! append-eligible), or appends it after
//! header-free content. A table the text scan
//! cannot locate unambiguously (a header-shaped
//! line inside a string, a dotted-key or inline
//! table form) refuses as
//! [`PolicyWriteRefusal::AmbiguousShape`] rather
//! than guessing — the write's safe direction,
//! matching the gate's. The pointer never flips
//! sideways: an existing pointer naming a
//! different backend refuses as
//! [`PolicyWriteRefusal::ConflictingBackend`],
//! so no write in this module can strand the
//! credentials a pointer records.
//!
//! ## Size limits at this surface
//!
//! A put into the keyring backend that fails
//! with the store-integrity class while the
//! envelope exceeds the Windows Credential
//! Manager blob limit is presented here as
//! [`SetupRefusal::OversizedEnvelope`] — a
//! size-limit condition, not corrupted stored
//! data (Jojo's blob-limit addendum). The
//! reclassification is Windows-gated: the limit
//! is a Windows platform fact, and on other
//! platforms the same envelope stores without
//! it, so an integrity failure there keeps its
//! own meaning.

use std::path::Path;
use std::time::Duration;

use super::super::client::{
    is_gevcard_header_line, try_append_provider_to_config, AppendAttempt, AppendFailure,
    AuthMethod, CredentialEnvelope, CredentialError, CredentialStore, Provider, StoreWriteOutcome,
};
use super::super::persist::{self, PersistError, TransactOpts, VerifiedOutcome};
use super::keyring::KeyringPersistence;
#[cfg(windows)]
use super::keyring::{exceeds_windows_blob_limit, WINDOWS_CREDENTIAL_BLOB_LIMIT};

// ---------- the policy values ----------

/// The storage policy as written in the
/// `[gevcard]` table (and the value in force
/// when no table exists: `Auto`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StoragePolicy {
    /// Resolve to a concrete backend at initial
    /// setup only; the choice is then persisted
    /// and governs (see the module docs).
    #[default]
    Auto,
    /// The operating system's credential store.
    Keyring,
    /// The restricted plaintext file
    /// (`gevcard.toml`).
    File,
}

impl StoragePolicy {
    /// The `ai.toml` spelling.
    pub fn as_str(&self) -> &'static str {
        match self {
            StoragePolicy::Auto => "auto",
            StoragePolicy::Keyring => "keyring",
            StoragePolicy::File => "file",
        }
    }

    /// Parse a `storage` value: trimmed and
    /// case-insensitive, the way `auth` parses.
    /// Anything else is unrecognized — the caller
    /// makes it a configuration error, never a
    /// silent choice.
    pub fn parse(value: &str) -> Option<StoragePolicy> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(StoragePolicy::Auto),
            "keyring" => Some(StoragePolicy::Keyring),
            "file" => Some(StoragePolicy::File),
            _ => None,
        }
    }

    /// The backend an explicit policy names, or
    /// `None` for `auto` (whose backend is a
    /// setup-time resolution, not a policy fact).
    pub fn named_backend(&self) -> Option<StorageBackend> {
        match self {
            StoragePolicy::Auto => None,
            StoragePolicy::Keyring => Some(StorageBackend::Keyring),
            StoragePolicy::File => Some(StorageBackend::File),
        }
    }
}

/// A concrete credential-store backend: where
/// credentials actually live. The persisted
/// pointer is one of these; resolution produces
/// one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageBackend {
    /// The operating system's credential store
    /// (the keyring backend).
    Keyring,
    /// The restricted plaintext file
    /// (`gevcard.toml`).
    File,
}

impl StorageBackend {
    /// The `ai.toml` spelling (the pointer's
    /// `backend` value).
    pub fn as_str(&self) -> &'static str {
        match self {
            StorageBackend::Keyring => "keyring",
            StorageBackend::File => "file",
        }
    }

    /// Parse a `backend` value, with
    /// [`StoragePolicy::parse`]'s discipline.
    pub fn parse(value: &str) -> Option<StorageBackend> {
        match value.trim().to_ascii_lowercase().as_str() {
            "keyring" => Some(StorageBackend::Keyring),
            "file" => Some(StorageBackend::File),
            _ => None,
        }
    }
}

/// The explicit consent signal for plaintext
/// storage (see the module docs): a required
/// parameter of the setup flow, so no call site
/// can land a credential in the file backend
/// without naming its approval — or its absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaintextConsent {
    /// The caller approves storing the credential
    /// in the plaintext file backend if the flow
    /// lands there.
    Approved,
    /// No approval: a flow that would put a
    /// credential into the file backend refuses
    /// instead ([`SetupRefusal::PlaintextNotApproved`]).
    Withheld,
}

// ---------- parsing and resolution ----------

/// Why a `[gevcard]` policy could not be read
/// or resolved: an explicit configuration error,
/// surfaced as-is — never folded into a default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyError {
    /// The file's text is not valid TOML.
    Unparseable,
    /// The `[gevcard]` table or one of its keys
    /// has the wrong shape (the table is not a
    /// table, a value is not a string).
    WrongShape(&'static str),
    /// The `storage` value names no policy.
    UnrecognizedStorage(String),
    /// The `backend` value names no backend.
    UnrecognizedBackend(String),
    /// The file could not be read (other than
    /// being absent, which is the default policy).
    Unreadable(std::io::ErrorKind),
    /// An explicit policy disagrees with the
    /// persisted pointer: managed switching is
    /// not exposed (migration is deferred), so
    /// the disagreement is an error naming both,
    /// never a silent switch that would strand
    /// the recorded backend's credentials.
    ConflictingBackend {
        policy: StoragePolicy,
        persisted: StorageBackend,
    },
}

impl std::fmt::Display for PolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PolicyError::Unparseable => write!(f, "ai.toml is not valid TOML"),
            PolicyError::WrongShape(what) => write!(f, "the [gevcard] table is malformed: {what}"),
            PolicyError::UnrecognizedStorage(value) => write!(
                f,
                "unrecognized gevcard storage value {value:?} — expected \"auto\", \"keyring\", or \"file\""
            ),
            PolicyError::UnrecognizedBackend(value) => write!(
                f,
                "unrecognized gevcard backend value {value:?} — expected \"keyring\" or \"file\""
            ),
            PolicyError::Unreadable(kind) => {
                write!(f, "ai.toml could not be read ({kind:?})")
            }
            PolicyError::ConflictingBackend { policy, persisted } => write!(
                f,
                "the gevcard storage policy is {:?} but credentials are recorded in the {:?} backend; \
                 gev does not switch backends silently — restore the policy or remove the recorded backend",
                policy.as_str(),
                persisted.as_str()
            ),
        }
    }
}

impl std::error::Error for PolicyError {}

/// The parsed `[gevcard]` policy: the user's
/// policy as written, plus the persisted pointer
/// when a first verified store has recorded one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GevcardPolicy {
    policy: StoragePolicy,
    persisted_backend: Option<StorageBackend>,
}

impl GevcardPolicy {
    /// The policy as written (`Auto` when the
    /// table or the key is absent).
    pub fn policy(&self) -> StoragePolicy {
        self.policy
    }

    /// The persisted concrete backend, when a
    /// first verified store has recorded one.
    pub fn persisted_backend(&self) -> Option<StorageBackend> {
        self.persisted_backend
    }

    /// The backend in force (see the module
    /// docs): the persisted pointer governs when
    /// present; an explicit policy names its
    /// backend from the start; `auto` with no
    /// pointer is unresolved (`Ok(None)`) — its
    /// backend is a setup-time choice, not a
    /// policy fact. A disagreement between an
    /// explicit policy and the pointer is the
    /// [`PolicyError::ConflictingBackend`] error.
    pub fn effective_backend(&self) -> Result<Option<StorageBackend>, PolicyError> {
        if let Some(persisted) = self.persisted_backend {
            if let Some(named) = self.policy.named_backend() {
                if named != persisted {
                    return Err(PolicyError::ConflictingBackend {
                        policy: self.policy,
                        persisted,
                    });
                }
            }
            return Ok(Some(persisted));
        }
        Ok(self.policy.named_backend())
    }
}

/// Parse the `[gevcard]` policy from `ai.toml`
/// text. An absent table (or absent keys) is the
/// default policy; anything present but
/// unrecognized or wrongly shaped is a
/// [`PolicyError`] — the parser never guesses a
/// policy around an explicit value.
pub fn parse_policy(text: &str) -> Result<GevcardPolicy, PolicyError> {
    let value: toml::Value = toml::from_str(text).map_err(|_| PolicyError::Unparseable)?;
    let Some(table) = value.get("gevcard") else {
        return Ok(GevcardPolicy::default());
    };
    let Some(table) = table.as_table() else {
        return Err(PolicyError::WrongShape("the gevcard key is not a table"));
    };
    let mut out = GevcardPolicy::default();
    if let Some(storage) = table.get("storage") {
        let Some(storage) = storage.as_str() else {
            return Err(PolicyError::WrongShape("storage is not a string"));
        };
        out.policy = StoragePolicy::parse(storage)
            .ok_or_else(|| PolicyError::UnrecognizedStorage(storage.to_string()))?;
    }
    if let Some(backend) = table.get("backend") {
        let Some(backend) = backend.as_str() else {
            return Err(PolicyError::WrongShape("backend is not a string"));
        };
        out.persisted_backend = Some(
            StorageBackend::parse(backend)
                .ok_or_else(|| PolicyError::UnrecognizedBackend(backend.to_string()))?,
        );
    }
    Ok(out)
}

/// Load the `[gevcard]` policy from the `ai.toml`
/// at `path`: an absent file is the default
/// policy; a present file is parsed strictly
/// ([`parse_policy`]).
pub fn load_policy_from(path: &Path) -> Result<GevcardPolicy, PolicyError> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_policy(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(GevcardPolicy::default()),
        Err(e) => Err(PolicyError::Unreadable(e.kind())),
    }
}

/// The installed credential store (A6e-E4): the
/// live backend a host hands the engine's
/// resolver, selected by the policy in the
/// `ai.toml` at `ai_path` — the persisted pointer
/// or the explicit policy's backend, exactly as
/// [`GevcardPolicy::effective_backend`] resolves
/// it. No re-resolution, no silent downgrade: a
/// policy that cannot be read or whose explicit
/// value disagrees with the persisted pointer is
/// the [`PolicyError`] itself (the caller
/// refuses safely and surfaces it), and `auto`
/// with no pointer yet is `Ok(None)` — no
/// backend is in force until a first verified
/// setup persists one, so `stored` resolution
/// reports the store unavailable rather than
/// guessing a backend.
///
/// The file backend's store file is the
/// `gevcard.toml` beside this `ai.toml` (the
/// shared config directory's layout); the
/// keyring backend is the platform store the
/// `keyring` facade selects.
pub fn installed_store(
    ai_path: &Path,
) -> Result<Option<std::sync::Arc<dyn CredentialStore>>, PolicyError> {
    let policy = load_policy_from(ai_path)?;
    let Some(backend) = policy.effective_backend()? else {
        return Ok(None);
    };
    let store: std::sync::Arc<dyn CredentialStore> = match backend {
        StorageBackend::Keyring => std::sync::Arc::new(
            super::keyring::KeyringCredentialStore::for_ai_path(ai_path),
        ),
        StorageBackend::File => {
            let dir = ai_path.parent().unwrap_or_else(|| Path::new(""));
            std::sync::Arc::new(super::FileCredentialStore::new(
                dir.join("gevcard.toml"),
            ))
        }
    };
    Ok(Some(store))
}

// ---------- the pointer write ----------

/// What a [`persist_backend`] call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerOutcome {
    /// The pointer was written and verified
    /// under the transaction's lock.
    Persisted,
    /// The pointer already named this backend;
    /// nothing was written.
    AlreadyPersisted,
    /// The pointer write committed, but its
    /// in-lock verification or durability could
    /// not be confirmed — the committed-but-
    /// unconfirmed class: a retry resolves it
    /// (the pointer either reads back as this
    /// backend, or the write is re-attempted).
    PersistedUnconfirmed,
}

/// Why the pointer write's transform refused:
/// the file's state does not admit the write,
/// and nothing was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyWriteRefusal {
    /// The file is not valid TOML, or its
    /// `[gevcard]` values are not a readable
    /// policy — the strict write does not touch
    /// a configuration it cannot read.
    InvalidPolicy(PolicyError),
    /// The `[gevcard]` table exists (or not) in a
    /// form the textual scan cannot locate
    /// unambiguously: a header-shaped line inside
    /// a string, a dotted-key or inline-table
    /// form. The writer is not a general TOML
    /// writer and does not guess.
    AmbiguousShape,
    /// The persisted pointer already names a
    /// different backend: the pointer never flips
    /// sideways, so no write can strand the
    /// credentials the existing pointer records.
    ConflictingBackend {
        existing: StorageBackend,
        target: StorageBackend,
    },
}

impl std::fmt::Display for PolicyWriteRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PolicyWriteRefusal::InvalidPolicy(e) => {
                write!(f, "the storage policy could not be recorded: {e}")
            }
            PolicyWriteRefusal::AmbiguousShape => write!(
                f,
                "the [gevcard] table's shape does not admit a safe policy write"
            ),
            PolicyWriteRefusal::ConflictingBackend { existing, target } => write!(
                f,
                "the recorded backend is {:?}; refusing to flip the policy pointer to {:?} \
                 without moving its credentials",
                existing.as_str(),
                target.as_str()
            ),
        }
    }
}

/// A failure of the pointer write: the refusal
/// verdicts and the persistence failures are
/// different facts, kept apart the way the A6c
/// taxonomy keeps them (nothing was committed
/// for every variant here — the committed-but-
/// unconfirmed case is an outcome, not a
/// failure: see [`PointerOutcome::PersistedUnconfirmed`]).
#[derive(Debug)]
pub enum PolicyWriteFailure {
    /// The sidecar lock file could not be opened
    /// or created. Nothing was written.
    LockUnavailable(std::io::Error),
    /// Another process held the lock past the
    /// strict deadline. Nothing was written.
    LockContended,
    /// The file could not be re-read inside the
    /// lock. Nothing was written.
    ReadFailed(std::io::Error),
    /// A failure before the atomic replace
    /// committed. The file is untouched.
    PreCommit(std::io::Error),
    /// The transform refused (see
    /// [`PolicyWriteRefusal`]). The file is
    /// untouched.
    Refused(PolicyWriteRefusal),
}

impl std::fmt::Display for PolicyWriteFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PolicyWriteFailure::LockUnavailable(e) => {
                write!(f, "the ai.toml lock file could not be opened: {e}")
            }
            PolicyWriteFailure::LockContended => {
                write!(f, "another gev process is updating ai.toml")
            }
            PolicyWriteFailure::ReadFailed(e) => {
                write!(f, "ai.toml could not be read: {e}")
            }
            PolicyWriteFailure::PreCommit(e) => {
                write!(f, "the policy write failed before it was committed: {e}")
            }
            PolicyWriteFailure::Refused(r) => write!(f, "{r}"),
        }
    }
}

impl std::error::Error for PolicyWriteFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PolicyWriteFailure::LockUnavailable(e)
            | PolicyWriteFailure::ReadFailed(e)
            | PolicyWriteFailure::PreCommit(e) => Some(e),
            PolicyWriteFailure::LockContended => None,
            PolicyWriteFailure::Refused(r) => match r {
                PolicyWriteRefusal::InvalidPolicy(e) => Some(e),
                _ => None,
            },
        }
    }
}

/// The pointer write's transform: judge the
/// fresh text and produce the text with the
/// pointer recorded (see the module docs for
/// the discipline). `Ok(None)` is "already
/// recorded — no change".
fn pointer_transform(
    policy_in_force: StoragePolicy,
    backend: StorageBackend,
) -> impl FnOnce(Option<&str>) -> Result<Option<String>, PolicyWriteRefusal> {
    move |current| {
        let text = current.unwrap_or("");
        let existing = parse_policy(text)
            .map_err(|e| PolicyWriteRefusal::InvalidPolicy(e))?;
        match existing.persisted_backend {
            Some(recorded) if recorded == backend => return Ok(None),
            Some(recorded) => {
                return Err(PolicyWriteRefusal::ConflictingBackend {
                    existing: recorded,
                    target: backend,
                });
            }
            None => {}
        }
        // Locate the table textually, by the
        // exact header spelling the append gate
        // admits — and require the textual count
        // to agree with the parsed structure, so
        // a header-shaped line inside a string,
        // or a table with no header line at all
        // (dotted-key / inline form), refuses
        // rather than being guessed at.
        let value: toml::Value =
            toml::from_str(text).map_err(|_| PolicyWriteRefusal::InvalidPolicy(PolicyError::Unparseable))?;
        let table_in_value = value.get("gevcard").is_some();
        let pieces: Vec<&str> = text.split_inclusive('\n').collect();
        let header_lines: Vec<usize> = pieces
            .iter()
            .enumerate()
            .filter(|(_, piece)| is_gevcard_header_line(piece.trim_start()))
            .map(|(i, _)| i)
            .collect();
        let expected = if table_in_value { 1 } else { 0 };
        if header_lines.len() != expected {
            return Err(PolicyWriteRefusal::AmbiguousShape);
        }
        let backend_line = format!("backend = \"{}\"\n", backend.as_str());
        let mut out = String::with_capacity(text.len() + 64);
        if let Some(&header) = header_lines.first() {
            // Insert directly under the header:
            // the next line is inside the table by
            // construction, whatever follows.
            for (i, piece) in pieces.iter().enumerate() {
                out.push_str(piece);
                if i == header {
                    if !piece.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(&backend_line);
                }
            }
            return Ok(Some(out));
        }
        // No table yet: create it in the leading
        // region — before the first header of any
        // kind, so the file stays append-eligible
        // — or after header-free content.
        let block = format!(
            "[gevcard]\nstorage = \"{}\"\nbackend = \"{}\"\n",
            policy_in_force.as_str(),
            backend.as_str()
        );
        let first_header = pieces
            .iter()
            .position(|piece| piece.trim_start().starts_with('['));
        match first_header {
            Some(at) => {
                for (i, piece) in pieces.iter().enumerate() {
                    if i == at {
                        out.push_str(&block);
                        out.push('\n');
                    }
                    out.push_str(piece);
                }
            }
            None => {
                out.push_str(text);
                if !text.is_empty() {
                    if !text.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push('\n');
                }
                out.push_str(&block);
            }
        }
        Ok(Some(out))
    }
}

/// Persist the policy pointer: record `backend`
/// as the backend the first verified store
/// landed in, in the `ai.toml` at `path` (see
/// the module docs). A strict write: it rides
/// the A6c transaction at the management
/// deadline and verifies the committed text
/// under the same lock. `policy_in_force` is
/// recorded as the table's `storage` line only
/// when the write creates the table — an
/// existing table's `storage` line is the user's
/// and is never rewritten here.
pub fn persist_backend(
    path: &Path,
    policy_in_force: StoragePolicy,
    backend: StorageBackend,
) -> Result<PointerOutcome, PolicyWriteFailure> {
    let opts = TransactOpts::new(Duration::from_secs(2));
    let result = persist::transact_verified(
        path,
        &opts,
        pointer_transform(policy_in_force, backend),
        |committed| {
            matches!(parse_policy(committed), Ok(p) if p.persisted_backend == Some(backend))
        },
    );
    match result {
        Ok(VerifiedOutcome::Verified) => Ok(PointerOutcome::Persisted),
        Ok(VerifiedOutcome::Unconfirmed) => Ok(PointerOutcome::PersistedUnconfirmed),
        Ok(VerifiedOutcome::Unchanged) => Ok(PointerOutcome::AlreadyPersisted),
        Err(PersistError::PostCommitDurability(_)) => Ok(PointerOutcome::PersistedUnconfirmed),
        Err(PersistError::Aborted(r)) => Err(PolicyWriteFailure::Refused(r)),
        Err(PersistError::LockUnavailable(e)) => Err(PolicyWriteFailure::LockUnavailable(e)),
        Err(PersistError::LockContended) => Err(PolicyWriteFailure::LockContended),
        Err(PersistError::ReadFailed(e)) => Err(PolicyWriteFailure::ReadFailed(e)),
        Err(PersistError::PreCommit(e)) => Err(PolicyWriteFailure::PreCommit(e)),
        Err(PersistError::MalformedContent) => Err(PolicyWriteFailure::Refused(
            PolicyWriteRefusal::InvalidPolicy(PolicyError::Unparseable),
        )),
    }
}

// ---------- the setup flow ----------

/// The keyring backend as a setup candidate:
/// the store, plus its surfaced persistence
/// property (the E2 surface the policy consults
/// before presenting the backend as persistent
/// storage).
pub struct KeyringCandidate<'a> {
    pub store: &'a dyn CredentialStore,
    pub persistence: KeyringPersistence,
}

/// The backends a setup flow may land in, as
/// trait objects: hosts construct the real
/// backends (E1/E2) and hand them in; a `None`
/// candidate is a backend the host does not
/// offer at all.
pub struct SetupStores<'a> {
    pub keyring: Option<KeyringCandidate<'a>>,
    pub file: Option<&'a dyn CredentialStore>,
}

impl<'a> SetupStores<'a> {
    fn store_for(&self, backend: StorageBackend) -> Option<&'a dyn CredentialStore> {
        match backend {
            StorageBackend::Keyring => self.keyring.as_ref().map(|c| c.store),
            StorageBackend::File => self.file,
        }
    }
}

/// How the credential half of a setup landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialHalf {
    /// This operation stored the credential; the
    /// outcome is the store's own (a committed-
    /// but-unconfirmed store is reported as such
    /// and still counts as landed — the backend
    /// accepted the write).
    Stored(StoreWriteOutcome),
    /// The credential was already in the backend
    /// with exactly this envelope — a retry
    /// recovering an earlier setup. No put was
    /// made: no duplicate copy exists because of
    /// this operation.
    AlreadyStored,
}

/// The setup report: which backend the
/// credential lives in and how it got there.
/// Together with the credential identifier the
/// caller passed, this is the orphan's
/// enumeration handle when a later half fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupReport {
    pub backend: StorageBackend,
    pub credential: CredentialHalf,
    /// The keyring backend's persistence
    /// property, when the credential lives
    /// there: surfaced, never silent (a caller
    /// presenting the backend states what kind
    /// of storage it is).
    pub keyring_persistence: Option<KeyringPersistence>,
}

/// Why a setup stored nothing.
#[derive(Debug)]
pub enum SetupRefusal {
    /// The policy itself is an explicit
    /// configuration error (unrecognized value,
    /// policy/pointer disagreement).
    Policy(PolicyError),
    /// The flow would put a credential into the
    /// plaintext file backend and the caller
    /// withheld consent: nothing was stored
    /// anywhere.
    PlaintextNotApproved,
    /// `auto` found no usable backend (no
    /// keyring candidate in persistent shape, no
    /// file candidate offered).
    NoUsableBackend,
    /// The policy names a backend the host did
    /// not offer a store for.
    MissingStore(StorageBackend),
    /// The chosen backend's store failed; the
    /// flow stopped before any configuration
    /// write (the ordering rule).
    Store(CredentialError),
    /// Under an unresolved `auto`, the
    /// credential already exists in **both**
    /// backends: the flow does not guess which
    /// copy governs, and creates no third state.
    DuplicateAcrossBackends,
    /// The envelope exceeds the named backend's
    /// size limit (the Windows Credential
    /// Manager blob limit): a size-limit
    /// condition, not corrupted stored data.
    OversizedEnvelope { backend: StorageBackend, limit: usize },
    /// The provider composition was asked to set
    /// up a provider that does not reference a
    /// stored credential.
    NotAStoredProvider,
}

impl std::fmt::Display for SetupRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SetupRefusal::Policy(e) => write!(f, "{e}"),
            SetupRefusal::PlaintextNotApproved => write!(
                f,
                "storing this credential would use the plaintext file backend, \
                 which was not approved"
            ),
            SetupRefusal::NoUsableBackend => {
                write!(f, "no usable credential backend is available")
            }
            SetupRefusal::MissingStore(b) => {
                write!(f, "the {:?} credential backend is not available", b.as_str())
            }
            SetupRefusal::Store(e) => write!(f, "the credential store failed: {e}"),
            SetupRefusal::DuplicateAcrossBackends => write!(
                f,
                "this credential already exists in both backends; \
                 gev will not guess which copy governs"
            ),
            SetupRefusal::OversizedEnvelope { backend, limit } => write!(
                f,
                "the credential is too large for the {:?} backend (limit {limit} bytes)",
                backend.as_str()
            ),
            SetupRefusal::NotAStoredProvider => write!(
                f,
                "the provider does not reference a stored credential"
            ),
        }
    }
}

impl std::error::Error for SetupRefusal {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SetupRefusal::Policy(e) => Some(e),
            SetupRefusal::Store(e) => Some(e),
            _ => None,
        }
    }
}

/// The outcome of a credential setup (the
/// credential + policy-pointer halves).
#[derive(Debug)]
pub enum SetupOutcome {
    /// Both halves landed: the credential is
    /// stored (verified) and the pointer is
    /// persisted (or already was).
    Complete {
        report: SetupReport,
        pointer: PointerOutcome,
    },
    /// The credential landed; the pointer write
    /// did not. PARTIAL success, naming both
    /// halves: the report says where the
    /// credential lives, the failure says why
    /// the pointer is missing. Nothing was
    /// rolled back; a retry recovers (see the
    /// module docs).
    Partial {
        report: SetupReport,
        pointer_failure: PolicyWriteFailure,
    },
    /// Nothing was stored (see [`SetupRefusal`]).
    Refused(SetupRefusal),
}

/// Map a store failure at the setup surface,
/// re-presenting the one class the addendum
/// names: a keyring put refused as store-
/// integrity while the envelope exceeds the
/// Windows blob limit is a size-limit condition
/// (Windows-gated — see the module docs).
fn classify_store_error(
    backend: StorageBackend,
    envelope: &CredentialEnvelope,
    error: CredentialError,
) -> SetupRefusal {
    #[cfg(windows)]
    if backend == StorageBackend::Keyring
        && error == CredentialError::Integrity
        && exceeds_windows_blob_limit(envelope)
    {
        return SetupRefusal::OversizedEnvelope {
            backend,
            limit: WINDOWS_CREDENTIAL_BLOB_LIMIT,
        };
    }
    let _ = (backend, envelope);
    SetupRefusal::Store(error)
}

/// Store into `backend`'s store, or recover the
/// identical envelope already there. The
/// consent rule lives here: a fresh put into
/// the file backend requires approval; finding
/// the credential already there does not (it
/// creates no plaintext storage).
fn store_or_recover(
    backend: StorageBackend,
    store: &dyn CredentialStore,
    consent: PlaintextConsent,
    credential: &str,
    envelope: &CredentialEnvelope,
) -> Result<CredentialHalf, SetupRefusal> {
    match store.get_credential(credential) {
        Ok(existing) if existing == *envelope => return Ok(CredentialHalf::AlreadyStored),
        Ok(_) => {}
        Err(CredentialError::Absent) => {}
        Err(e) => return Err(classify_store_error(backend, envelope, e)),
    }
    if backend == StorageBackend::File && consent != PlaintextConsent::Approved {
        return Err(SetupRefusal::PlaintextNotApproved);
    }
    match store.put_credential(credential, envelope) {
        Ok(outcome) => Ok(CredentialHalf::Stored(outcome)),
        Err(e) => Err(classify_store_error(backend, envelope, e)),
    }
}

/// The credential setup: store `envelope` under
/// `credential` in the backend the policy at
/// `ai_path` selects, then persist the policy
/// pointer (see the module docs for the full
/// semantics: ordering, consent, recovery, and
/// the partial-success matrix).
pub fn setup_store_credential(
    ai_path: &Path,
    stores: &SetupStores,
    consent: PlaintextConsent,
    credential: &str,
    envelope: &CredentialEnvelope,
) -> SetupOutcome {
    let policy = match load_policy_from(ai_path) {
        Ok(p) => p,
        Err(e) => return SetupOutcome::Refused(SetupRefusal::Policy(e)),
    };
    let effective = match policy.effective_backend() {
        Ok(e) => e,
        Err(e) => return SetupOutcome::Refused(SetupRefusal::Policy(e)),
    };

    // Choose the target backend and land the
    // credential half. `chosen` is (backend,
    // half, keyring persistence to surface).
    let chosen: Result<(StorageBackend, CredentialHalf, Option<KeyringPersistence>), SetupRefusal> =
        (|| {
            if let Some(backend) = effective {
                let Some(store) = stores.store_for(backend) else {
                    return Err(SetupRefusal::MissingStore(backend));
                };
                let half = store_or_recover(backend, store, consent, credential, envelope)?;
                let persistence = match backend {
                    StorageBackend::Keyring => {
                        stores.keyring.as_ref().map(|c| c.persistence)
                    }
                    StorageBackend::File => None,
                };
                return Ok((backend, half, persistence));
            }
            // Unresolved `auto`: probe for an
            // existing copy before any fresh
            // choice (the duplicate-free recovery
            // rule). Existence is established only
            // by a successful get.
            let keyring_probe = stores
                .keyring
                .as_ref()
                .map(|c| c.store.get_credential(credential));
            let file_probe = stores.file.map(|s| s.get_credential(credential));
            let keyring_found = match &keyring_probe {
                Some(Ok(existing)) => Some(existing.clone()),
                _ => None,
            };
            let file_found = match &file_probe {
                Some(Ok(existing)) => Some(existing.clone()),
                _ => None,
            };
            match (keyring_found, file_found) {
                (Some(_), Some(_)) => return Err(SetupRefusal::DuplicateAcrossBackends),
                (Some(existing), None) => {
                    let candidate = stores.keyring.as_ref().expect("probed above");
                    let half = if existing == *envelope {
                        CredentialHalf::AlreadyStored
                    } else {
                        match candidate.store.put_credential(credential, envelope) {
                            Ok(outcome) => CredentialHalf::Stored(outcome),
                            Err(e) => {
                                return Err(classify_store_error(
                                    StorageBackend::Keyring,
                                    envelope,
                                    e,
                                ))
                            }
                        }
                    };
                    return Ok((StorageBackend::Keyring, half, Some(candidate.persistence)));
                }
                (None, Some(existing)) => {
                    let store = stores.file.expect("probed above");
                    let half = if existing == *envelope {
                        CredentialHalf::AlreadyStored
                    } else {
                        // A different envelope under
                        // this id in the plaintext
                        // backend: replacing it puts
                        // a new secret on disk, so
                        // the consent rule applies.
                        if consent != PlaintextConsent::Approved {
                            return Err(SetupRefusal::PlaintextNotApproved);
                        }
                        match store.put_credential(credential, envelope) {
                            Ok(outcome) => CredentialHalf::Stored(outcome),
                            Err(e) => {
                                return Err(classify_store_error(
                                    StorageBackend::File,
                                    envelope,
                                    e,
                                ))
                            }
                        }
                    };
                    return Ok((StorageBackend::File, half, None));
                }
                (None, None) => {}
            }
            // Fresh choice: the keyring candidate
            // is usable only in persistent shape,
            // proven responsive by the probe above
            // having answered Absent for this id.
            let keyring_usable = stores.keyring.as_ref().is_some_and(|c| {
                c.persistence == KeyringPersistence::Persistent
                    && matches!(keyring_probe, Some(Err(CredentialError::Absent)))
            });
            if keyring_usable {
                let candidate = stores.keyring.as_ref().expect("usable above");
                return match candidate.store.put_credential(credential, envelope) {
                    Ok(outcome) => Ok((
                        StorageBackend::Keyring,
                        CredentialHalf::Stored(outcome),
                        Some(candidate.persistence),
                    )),
                    Err(e) => Err(classify_store_error(
                        StorageBackend::Keyring,
                        envelope,
                        e,
                    )),
                };
            }
            // The file candidate — with consent,
            // or not at all.
            let Some(store) = stores.file else {
                return Err(SetupRefusal::NoUsableBackend);
            };
            if consent != PlaintextConsent::Approved {
                return Err(SetupRefusal::PlaintextNotApproved);
            }
            match store.put_credential(credential, envelope) {
                Ok(outcome) => Ok((StorageBackend::File, CredentialHalf::Stored(outcome), None)),
                Err(e) => Err(classify_store_error(StorageBackend::File, envelope, e)),
            }
        })();

    let (backend, half, persistence) = match chosen {
        Ok(c) => c,
        Err(r) => return SetupOutcome::Refused(r),
    };
    let report = SetupReport {
        backend,
        credential: half,
        keyring_persistence: persistence,
    };
    // The pointer half: persisted only now that
    // the store has verified (or recovered).
    match persist_backend(ai_path, policy.policy(), backend) {
        Ok(pointer) => SetupOutcome::Complete { report, pointer },
        Err(failure) => SetupOutcome::Partial {
            report,
            pointer_failure: failure,
        },
    }
}

/// How the definition half of a provider setup
/// landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefinitionHalf {
    /// The `[[providers]]` entry was appended
    /// (with the append's own durability
    /// distinction carried through).
    Appended { durability_uncertain: bool },
    /// The entry was already in the file (a
    /// retry after a committed append).
    AlreadyCommitted,
}

/// Why the definition half of a provider setup
/// did not land.
#[derive(Debug)]
pub enum DefinitionFailure {
    /// The append gate refused: the file is not
    /// eligible for appending. Whether the
    /// definition falls back to `state.toml` is
    /// the caller's decision, as with the bare
    /// append.
    Ineligible,
    /// The append's persistence failed.
    Failed(AppendFailure),
}

/// The outcome of a full provider setup (the
/// credential + pointer + definition halves).
#[derive(Debug)]
pub enum ProviderSetupOutcome {
    /// Every half landed.
    Complete {
        report: SetupReport,
        pointer: PointerOutcome,
        definition: DefinitionHalf,
    },
    /// The credential landed; the pointer and/or
    /// the definition did not — each `Some` names
    /// a half that failed, each `None` a half
    /// that landed. The stored credential is an
    /// orphan: enumerable by its identifier (in
    /// `report`), reusable by a retry, never
    /// silently deleted.
    Partial {
        report: SetupReport,
        pointer_failure: Option<PolicyWriteFailure>,
        definition_failure: Option<DefinitionFailure>,
    },
    /// The credential did not land; per the
    /// ordering rule, no configuration write was
    /// attempted at all.
    Refused(SetupRefusal),
}

/// The full first-time setup of a `stored`
/// provider: store its credential (per
/// [`setup_store_credential`]), persist the
/// policy pointer, then append its definition
/// to `ai.toml`. The provider must reference a
/// stored credential (`auth = "stored"` with a
/// `credential` identifier — the identifier the
/// envelope is stored under, D7).
pub fn setup_stored_provider(
    ai_path: &Path,
    stores: &SetupStores,
    consent: PlaintextConsent,
    provider: &Provider,
    envelope: &CredentialEnvelope,
) -> ProviderSetupOutcome {
    if provider.auth != AuthMethod::Stored || provider.credential.is_empty() {
        return ProviderSetupOutcome::Refused(SetupRefusal::NotAStoredProvider);
    }
    let (report, pointer_failure) =
        match setup_store_credential(ai_path, stores, consent, &provider.credential, envelope) {
            SetupOutcome::Complete { report, pointer } => (report, Ok(pointer)),
            SetupOutcome::Partial {
                report,
                pointer_failure,
            } => (report, Err(pointer_failure)),
            SetupOutcome::Refused(r) => return ProviderSetupOutcome::Refused(r),
        };
    // The definition half is attempted even when
    // the pointer failed: the halves are
    // independent writes, and the report names
    // each one's state.
    let definition = match try_append_provider_to_config(ai_path, provider) {
        AppendAttempt::Appended {
            durability_uncertain,
        } => Ok(DefinitionHalf::Appended {
            durability_uncertain,
        }),
        AppendAttempt::AlreadyCommitted => Ok(DefinitionHalf::AlreadyCommitted),
        AppendAttempt::Ineligible => Err(DefinitionFailure::Ineligible),
        AppendAttempt::Failed(f) => Err(DefinitionFailure::Failed(f)),
    };
    match (pointer_failure, definition) {
        (Ok(pointer), Ok(definition)) => ProviderSetupOutcome::Complete {
            report,
            pointer,
            definition,
        },
        (pointer, definition) => ProviderSetupOutcome::Partial {
            report,
            pointer_failure: pointer.err(),
            definition_failure: definition.err(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::client::{AuthMethod, Provider};
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::Mutex;

    // ---------- helpers ----------

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> TestDir {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "gev-policy-test-{}-{}-{}",
                std::process::id(),
                tag,
                n
            ));
            std::fs::create_dir_all(&dir).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            // Windows: the host TEMP directory's
            // inherited ACLs can carry outsider
            // write ACEs the production directory
            // rule rightly refuses — the gevcard
            // TestDir discipline (E1 follow-up),
            // adopted here now that E4's tests put
            // a real file store in these dirs.
            #[cfg(windows)]
            super::super::winacl::apply_fixture_directory_descriptor(&dir).unwrap();
            TestDir(dir)
        }

        fn ai(&self, text: &str) -> PathBuf {
            let path = self.0.join("ai.toml");
            std::fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// An in-memory store double with put
    /// counting and fault injection (the flow's
    /// evidence instrument: a duplicate put is a
    /// number, not an impression).
    #[derive(Default)]
    struct MemoryStore {
        map: Mutex<BTreeMap<String, CredentialEnvelope>>,
        puts: AtomicUsize,
        get_error: Mutex<Option<CredentialError>>,
        put_error: Mutex<Option<CredentialError>>,
    }

    impl MemoryStore {
        fn preload(&self, id: &str, envelope: &CredentialEnvelope) {
            self.map
                .lock()
                .unwrap()
                .insert(id.to_string(), envelope.clone());
        }

        fn holds(&self, id: &str) -> Option<CredentialEnvelope> {
            self.map.lock().unwrap().get(id).cloned()
        }

        fn is_empty(&self) -> bool {
            self.map.lock().unwrap().is_empty()
        }
    }

    impl CredentialStore for MemoryStore {
        fn resolve_credential(&self, credential: &str) -> Result<String, super::super::super::client::StoreError> {
            match self.get_credential(credential) {
                Ok(e) => Ok(e.secret().as_str().to_string()),
                Err(CredentialError::Absent) => {
                    Err(super::super::super::client::StoreError::Absent)
                }
                Err(_) => Err(super::super::super::client::StoreError::Unavailable),
            }
        }

        fn get_credential(&self, credential: &str) -> Result<CredentialEnvelope, CredentialError> {
            if let Some(e) = *self.get_error.lock().unwrap() {
                return Err(e);
            }
            self.map
                .lock()
                .unwrap()
                .get(credential)
                .cloned()
                .ok_or(CredentialError::Absent)
        }

        fn put_credential(
            &self,
            credential: &str,
            envelope: &CredentialEnvelope,
        ) -> Result<StoreWriteOutcome, CredentialError> {
            self.puts.fetch_add(1, Ordering::Relaxed);
            if let Some(e) = *self.put_error.lock().unwrap() {
                return Err(e);
            }
            self.map
                .lock()
                .unwrap()
                .insert(credential.to_string(), envelope.clone());
            Ok(StoreWriteOutcome::Committed)
        }

        fn delete_credential(
            &self,
            credential: &str,
        ) -> Result<super::super::super::client::StoreDeleteOutcome, CredentialError> {
            match self.map.lock().unwrap().remove(credential) {
                Some(_) => Ok(super::super::super::client::StoreDeleteOutcome::Deleted),
                None => Ok(super::super::super::client::StoreDeleteOutcome::AlreadyAbsent),
            }
        }
    }

    fn envelope() -> CredentialEnvelope {
        CredentialEnvelope::new("https://provider.example", "fixture-secret").unwrap()
    }

    fn stores<'a>(
        keyring: &'a MemoryStore,
        persistence: KeyringPersistence,
        file: &'a MemoryStore,
    ) -> SetupStores<'a> {
        SetupStores {
            keyring: Some(KeyringCandidate {
                store: keyring,
                persistence,
            }),
            file: Some(file),
        }
    }

    const PROVIDERS_ONLY: &str =
        "[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\n";

    // ---------- parsing and resolution ----------

    #[test]
    fn policy_defaults_when_the_table_is_absent() {
        for text in ["", PROVIDERS_ONLY, "provider = \"One\"\n"] {
            let p = parse_policy(text).unwrap();
            assert_eq!(p.policy(), StoragePolicy::Auto);
            assert_eq!(p.persisted_backend(), None);
            assert_eq!(p.effective_backend().unwrap(), None);
        }
        // An absent file is the default policy too.
        let dir = TestDir::new("absent");
        assert_eq!(
            load_policy_from(&dir.0.join("nope.toml")).unwrap(),
            GevcardPolicy::default()
        );
    }

    #[test]
    fn policy_parses_explicit_values_and_the_pointer() {
        let p = parse_policy("[gevcard]\nstorage = \"keyring\"\nbackend = \"keyring\"\n").unwrap();
        assert_eq!(p.policy(), StoragePolicy::Keyring);
        assert_eq!(p.persisted_backend(), Some(StorageBackend::Keyring));
        let p = parse_policy("[gevcard]\nstorage = \"file\"\n").unwrap();
        assert_eq!(p.policy(), StoragePolicy::File);
        assert_eq!(p.persisted_backend(), None);
        // The pointer alone (a table the pointer
        // write created records both lines, but a
        // hand-trimmed table may carry only it).
        let p = parse_policy("[gevcard]\nbackend = \"file\"\n").unwrap();
        assert_eq!(p.policy(), StoragePolicy::Auto);
        assert_eq!(p.persisted_backend(), Some(StorageBackend::File));
    }

    #[test]
    fn policy_parse_is_trimmed_and_case_insensitive() {
        // The `auth` value discipline: an explicit
        // value is read leniently in case and
        // padding, strictly in vocabulary.
        let p = parse_policy("[gevcard]\nstorage = \" Keyring \"\nbackend = \"FILE\"\n").unwrap();
        assert_eq!(p.policy(), StoragePolicy::Keyring);
        assert_eq!(p.persisted_backend(), Some(StorageBackend::File));
    }

    #[test]
    fn policy_unrecognized_storage_is_an_explicit_error() {
        assert_eq!(
            parse_policy("[gevcard]\nstorage = \"bogus\"\n"),
            Err(PolicyError::UnrecognizedStorage("bogus".to_string()))
        );
        assert_eq!(
            parse_policy("[gevcard]\nstorage = \"\"\n"),
            Err(PolicyError::UnrecognizedStorage(String::new()))
        );
    }

    #[test]
    fn policy_unrecognized_backend_is_an_explicit_error() {
        assert_eq!(
            parse_policy("[gevcard]\nbackend = \"vault\"\n"),
            Err(PolicyError::UnrecognizedBackend("vault".to_string()))
        );
    }

    #[test]
    fn policy_wrong_shapes_are_explicit_errors() {
        assert_eq!(parse_policy("this is = not toml =\n"), Err(PolicyError::Unparseable));
        assert!(matches!(
            parse_policy("gevcard = \"file\"\n"),
            Err(PolicyError::WrongShape(_))
        ));
        assert!(matches!(
            parse_policy("[gevcard]\nstorage = 3\n"),
            Err(PolicyError::WrongShape(_))
        ));
        assert!(matches!(
            parse_policy("[gevcard]\nbackend = true\n"),
            Err(PolicyError::WrongShape(_))
        ));
    }

    #[test]
    fn effective_backend_resolution_rules() {
        // Explicit policies name their backend from
        // the start.
        let p = parse_policy("[gevcard]\nstorage = \"keyring\"\n").unwrap();
        assert_eq!(p.effective_backend().unwrap(), Some(StorageBackend::Keyring));
        let p = parse_policy("[gevcard]\nstorage = \"file\"\n").unwrap();
        assert_eq!(p.effective_backend().unwrap(), Some(StorageBackend::File));
        // The persisted pointer governs under auto.
        let p = parse_policy("[gevcard]\nstorage = \"auto\"\nbackend = \"file\"\n").unwrap();
        assert_eq!(p.effective_backend().unwrap(), Some(StorageBackend::File));
        // Agreement between an explicit policy and
        // the pointer is the normal post-setup
        // state.
        let p = parse_policy("[gevcard]\nstorage = \"file\"\nbackend = \"file\"\n").unwrap();
        assert_eq!(p.effective_backend().unwrap(), Some(StorageBackend::File));
        // Disagreement is an explicit error naming
        // both — never a silent switch.
        let p = parse_policy("[gevcard]\nstorage = \"file\"\nbackend = \"keyring\"\n").unwrap();
        assert_eq!(
            p.effective_backend(),
            Err(PolicyError::ConflictingBackend {
                policy: StoragePolicy::File,
                persisted: StorageBackend::Keyring,
            })
        );
    }

    #[test]
    fn template_carries_the_active_auto_policy() {
        // The shipped template's [gevcard] table
        // parses to the unresolved auto policy.
        let p = parse_policy(super::super::super::client::AI_TEMPLATE).unwrap();
        assert_eq!(p, GevcardPolicy::default());
    }

    // ---------- the pointer write ----------

    #[test]
    fn persist_creates_the_table_before_the_providers() {
        let dir = TestDir::new("create-before");
        let path = dir.ai(PROVIDERS_ONLY);
        let outcome = persist_backend(&path, StoragePolicy::Auto, StorageBackend::Keyring).unwrap();
        assert_eq!(outcome, PointerOutcome::Persisted);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("[gevcard]\nstorage = \"auto\"\nbackend = \"keyring\"\n\n[[providers]]"),
            "the table is created in the leading region: {text}"
        );
        assert!(text.ends_with(PROVIDERS_ONLY), "the original bytes follow intact");
        let p = parse_policy(&text).unwrap();
        assert_eq!(p.persisted_backend(), Some(StorageBackend::Keyring));
    }

    #[test]
    fn persist_creates_the_file_when_absent() {
        let dir = TestDir::new("create-file");
        let path = dir.0.join("ai.toml");
        let outcome = persist_backend(&path, StoragePolicy::Auto, StorageBackend::File).unwrap();
        assert_eq!(outcome, PointerOutcome::Persisted);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "[gevcard]\nstorage = \"auto\"\nbackend = \"file\"\n");
    }

    #[test]
    fn persist_inserts_the_pointer_under_an_existing_header() {
        let dir = TestDir::new("insert-under");
        let original = "[gevcard]\nstorage = \"file\"\n\n[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\n";
        let path = dir.ai(original);
        let outcome = persist_backend(&path, StoragePolicy::File, StorageBackend::File).unwrap();
        assert_eq!(outcome, PointerOutcome::Persisted);
        let text = std::fs::read_to_string(&path).unwrap();
        // The pointer lands directly under the
        // header; the user's storage line and
        // everything after it are byte-identical.
        assert_eq!(
            text,
            "[gevcard]\nbackend = \"file\"\nstorage = \"file\"\n\n[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\n"
        );
    }

    #[test]
    fn persist_is_already_persisted_when_the_pointer_matches() {
        let dir = TestDir::new("already");
        let original = "[gevcard]\nstorage = \"auto\"\nbackend = \"keyring\"\n";
        let path = dir.ai(original);
        let outcome = persist_backend(&path, StoragePolicy::Auto, StorageBackend::Keyring).unwrap();
        assert_eq!(outcome, PointerOutcome::AlreadyPersisted);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn persist_refuses_a_sideways_pointer_flip() {
        // The pointer never flips sideways: a
        // recorded keyring backend refuses a file
        // pointer, so no write can strand the
        // credentials the pointer records.
        let dir = TestDir::new("sideways");
        let original = "[gevcard]\nstorage = \"auto\"\nbackend = \"keyring\"\n";
        let path = dir.ai(original);
        let err = persist_backend(&path, StoragePolicy::Auto, StorageBackend::File).unwrap_err();
        assert!(matches!(
            err,
            PolicyWriteFailure::Refused(PolicyWriteRefusal::ConflictingBackend {
                existing: StorageBackend::Keyring,
                target: StorageBackend::File,
            })
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn persist_refuses_an_unparseable_file() {
        let dir = TestDir::new("unparseable");
        let original = "this is = not toml =\n";
        let path = dir.ai(original);
        let err = persist_backend(&path, StoragePolicy::Auto, StorageBackend::Keyring).unwrap_err();
        assert!(matches!(
            err,
            PolicyWriteFailure::Refused(PolicyWriteRefusal::InvalidPolicy(PolicyError::Unparseable))
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn persist_refuses_a_header_line_inside_a_string() {
        // The parsed structure has no [gevcard]
        // table, but the textual scan finds a
        // header-shaped line inside a multi-line
        // string: the counts disagree, and the
        // strict write refuses rather than
        // guessing where the table is.
        let dir = TestDir::new("string-header");
        let original = "system_prompt_extra = \"\"\"\n[gevcard]\n\"\"\"\n";
        let path = dir.ai(original);
        let err = persist_backend(&path, StoragePolicy::Auto, StorageBackend::Keyring).unwrap_err();
        assert!(matches!(
            err,
            PolicyWriteFailure::Refused(PolicyWriteRefusal::AmbiguousShape)
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn persist_refuses_a_dotted_key_table() {
        // A dotted-key [gevcard] parses as policy
        // but has no header line to write under:
        // the writer refuses the shape (it is not
        // a general TOML writer), while the reader
        // keeps reading it fine.
        let dir = TestDir::new("dotted");
        let original = "gevcard.storage = \"keyring\"\n";
        let path = dir.ai(original);
        assert_eq!(
            parse_policy(original).unwrap().policy(),
            StoragePolicy::Keyring
        );
        let err = persist_backend(&path, StoragePolicy::Keyring, StorageBackend::Keyring).unwrap_err();
        assert!(matches!(
            err,
            PolicyWriteFailure::Refused(PolicyWriteRefusal::AmbiguousShape)
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn persist_updates_a_trailing_table_in_place() {
        // A hand-placed [gevcard] after the
        // providers (a shape the append gate
        // refuses for provider appends) is still
        // the policy's table: the pointer write
        // updates it where it stands.
        let dir = TestDir::new("trailing");
        let original = "[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\n\n[gevcard]\nstorage = \"auto\"\n";
        let path = dir.ai(original);
        let outcome = persist_backend(&path, StoragePolicy::Auto, StorageBackend::Keyring).unwrap();
        assert_eq!(outcome, PointerOutcome::Persisted);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\n\n[gevcard]\nbackend = \"keyring\"\nstorage = \"auto\"\n"
        );
    }

    #[test]
    fn persist_appends_the_table_after_header_free_content() {
        let dir = TestDir::new("append-table");
        let original = "provider = \"One\"\nmodel = \"m1\"\n";
        let path = dir.ai(original);
        let outcome = persist_backend(&path, StoragePolicy::Auto, StorageBackend::Keyring).unwrap();
        assert_eq!(outcome, PointerOutcome::Persisted);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "provider = \"One\"\nmodel = \"m1\"\n\n[gevcard]\nstorage = \"auto\"\nbackend = \"keyring\"\n"
        );
    }

    // ---------- the setup flow ----------

    #[test]
    fn setup_auto_stores_into_keyring_and_persists_the_pointer() {
        let dir = TestDir::new("auto-keyring");
        let path = dir.ai(PROVIDERS_ONLY);
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        // No consent: auto must still work — it
        // lands on the keyring, never on file.
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            "main",
            &envelope(),
        );
        match outcome {
            SetupOutcome::Complete { report, pointer } => {
                assert_eq!(report.backend, StorageBackend::Keyring);
                assert_eq!(
                    report.credential,
                    CredentialHalf::Stored(StoreWriteOutcome::Committed)
                );
                assert_eq!(report.keyring_persistence, Some(KeyringPersistence::Persistent));
                assert_eq!(pointer, PointerOutcome::Persisted);
            }
            other => panic!("expected Complete, got {other:?}"),
        }
        assert_eq!(keyring.puts.load(Ordering::Relaxed), 1);
        assert_eq!(keyring.holds("main"), Some(envelope()));
        assert!(file.is_empty(), "auto without consent never touches file");
        let p = load_policy_from(&path).unwrap();
        assert_eq!(p.persisted_backend(), Some(StorageBackend::Keyring));
    }

    #[test]
    fn setup_auto_never_lands_on_file_without_consent() {
        // The keyring candidate is process-only
        // (the mock's shape): not persistent
        // storage, so auto cannot choose it. The
        // only remaining candidate is file, and
        // consent is withheld — nothing is stored
        // anywhere, and no configuration is
        // written.
        let dir = TestDir::new("auto-noconsent");
        let path = dir.ai(PROVIDERS_ONLY);
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::ProcessOnly, &file);
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            "main",
            &envelope(),
        );
        assert!(
            matches!(outcome, SetupOutcome::Refused(SetupRefusal::PlaintextNotApproved)),
            "got {outcome:?}"
        );
        assert_eq!(keyring.puts.load(Ordering::Relaxed), 0);
        assert_eq!(file.puts.load(Ordering::Relaxed), 0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), PROVIDERS_ONLY);
    }

    #[test]
    fn setup_auto_lands_on_file_with_consent_when_keyring_is_not_persistent() {
        let dir = TestDir::new("auto-file-consent");
        let path = dir.ai(PROVIDERS_ONLY);
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::SessionScoped, &file);
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Approved,
            "main",
            &envelope(),
        );
        match outcome {
            SetupOutcome::Complete { report, .. } => {
                assert_eq!(report.backend, StorageBackend::File);
                assert_eq!(report.keyring_persistence, None);
            }
            other => panic!("expected Complete, got {other:?}"),
        }
        assert_eq!(file.holds("main"), Some(envelope()));
        assert!(keyring.is_empty());
        let p = load_policy_from(&path).unwrap();
        assert_eq!(p.persisted_backend(), Some(StorageBackend::File));
    }

    #[test]
    fn setup_auto_falls_to_file_when_the_keyring_store_is_unavailable() {
        // A keyring that cannot answer a probe
        // (no Secret Service session — the E2
        // headless case) is not a usable
        // candidate; auto proceeds to file, with
        // consent.
        let dir = TestDir::new("auto-keyring-down");
        let path = dir.ai(PROVIDERS_ONLY);
        let keyring = MemoryStore::default();
        *keyring.get_error.lock().unwrap() = Some(CredentialError::Unavailable);
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Approved,
            "main",
            &envelope(),
        );
        match outcome {
            SetupOutcome::Complete { report, .. } => {
                assert_eq!(report.backend, StorageBackend::File);
            }
            other => panic!("expected Complete, got {other:?}"),
        }
        assert_eq!(file.holds("main"), Some(envelope()));
    }

    #[test]
    fn setup_explicit_file_requires_consent() {
        let dir = TestDir::new("explicit-file");
        let path = dir.ai("[gevcard]\nstorage = \"file\"\n");
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            "main",
            &envelope(),
        );
        assert!(
            matches!(outcome, SetupOutcome::Refused(SetupRefusal::PlaintextNotApproved)),
            "an explicit file policy still needs the operation's consent: {outcome:?}"
        );
        assert!(file.is_empty());
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Approved,
            "main",
            &envelope(),
        );
        match outcome {
            SetupOutcome::Complete { report, .. } => {
                assert_eq!(report.backend, StorageBackend::File);
            }
            other => panic!("expected Complete, got {other:?}"),
        }
        let p = load_policy_from(&path).unwrap();
        assert_eq!(p.policy(), StoragePolicy::File);
        assert_eq!(p.persisted_backend(), Some(StorageBackend::File));
    }

    #[test]
    fn setup_explicit_keyring_needs_no_consent() {
        let dir = TestDir::new("explicit-keyring");
        let path = dir.ai("[gevcard]\nstorage = \"keyring\"\n");
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            "main",
            &envelope(),
        );
        match outcome {
            SetupOutcome::Complete { report, .. } => {
                assert_eq!(report.backend, StorageBackend::Keyring);
            }
            other => panic!("expected Complete, got {other:?}"),
        }
        assert!(file.is_empty());
    }

    #[test]
    fn setup_unrecognized_policy_stores_nothing_and_writes_nothing() {
        let dir = TestDir::new("bogus-policy");
        let original = "[gevcard]\nstorage = \"bogus\"\n";
        let path = dir.ai(original);
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Approved,
            "main",
            &envelope(),
        );
        assert!(
            matches!(
                outcome,
                SetupOutcome::Refused(SetupRefusal::Policy(PolicyError::UnrecognizedStorage(_)))
            ),
            "an unrecognized value is a configuration error, never a silent file choice: {outcome:?}"
        );
        assert!(keyring.is_empty() && file.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn setup_policy_pointer_conflict_is_an_error() {
        // A hand edit set storage = "file" while
        // the pointer records keyring: resolution
        // refuses with the conflict, and the setup
        // stores nothing anywhere.
        let dir = TestDir::new("conflict");
        let path = dir.ai("[gevcard]\nstorage = \"file\"\nbackend = \"keyring\"\n");
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Approved,
            "main",
            &envelope(),
        );
        assert!(
            matches!(
                outcome,
                SetupOutcome::Refused(SetupRefusal::Policy(PolicyError::ConflictingBackend {
                    ..
                }))
            ),
            "got {outcome:?}"
        );
        assert!(keyring.is_empty() && file.is_empty());
    }

    #[test]
    fn setup_store_failure_writes_no_configuration() {
        // The ordering rule: a failed store stops
        // the flow before any configuration write,
        // and a reached store's failure is final —
        // no silent fallthrough to the other
        // backend.
        let dir = TestDir::new("store-fails");
        let path = dir.ai(PROVIDERS_ONLY);
        let keyring = MemoryStore::default();
        *keyring.put_error.lock().unwrap() = Some(CredentialError::Denied);
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Approved,
            "main",
            &envelope(),
        );
        assert!(
            matches!(
                outcome,
                SetupOutcome::Refused(SetupRefusal::Store(CredentialError::Denied))
            ),
            "got {outcome:?}"
        );
        assert!(file.is_empty(), "no fallback to file after a reached store fails");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), PROVIDERS_ONLY);
    }

    #[test]
    fn setup_persisted_backend_governs_later_setups() {
        // After the first setup recorded the file
        // backend, a later setup under auto uses
        // the persisted backend — it does not
        // re-resolve to the (usable) keyring.
        let dir = TestDir::new("persisted-governs");
        let path = dir.ai("[gevcard]\nstorage = \"auto\"\nbackend = \"file\"\n");
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        // A fresh put into the persisted file
        // backend still needs consent.
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            "main",
            &envelope(),
        );
        assert!(
            matches!(outcome, SetupOutcome::Refused(SetupRefusal::PlaintextNotApproved)),
            "got {outcome:?}"
        );
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Approved,
            "main",
            &envelope(),
        );
        match outcome {
            SetupOutcome::Complete { report, pointer } => {
                assert_eq!(report.backend, StorageBackend::File);
                assert_eq!(pointer, PointerOutcome::AlreadyPersisted);
            }
            other => panic!("expected Complete, got {other:?}"),
        }
        assert_eq!(keyring.puts.load(Ordering::Relaxed), 0);
        assert_eq!(file.holds("main"), Some(envelope()));
    }

    #[test]
    fn setup_recovers_an_existing_file_copy_without_fresh_consent() {
        // A previous (consented) setup landed the
        // credential in file but its pointer write
        // failed. The retry finds the copy by
        // probing — before auto's fresh choice
        // could pick the keyring — and completes
        // with no new put anywhere and no fresh
        // consent (recovery creates no plaintext).
        let dir = TestDir::new("recover-file");
        let path = dir.ai("");
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        file.preload("main", &envelope());
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            "main",
            &envelope(),
        );
        match outcome {
            SetupOutcome::Complete { report, .. } => {
                assert_eq!(report.backend, StorageBackend::File);
                assert_eq!(report.credential, CredentialHalf::AlreadyStored);
            }
            other => panic!("expected Complete, got {other:?}"),
        }
        assert_eq!(keyring.puts.load(Ordering::Relaxed), 0);
        assert_eq!(file.puts.load(Ordering::Relaxed), 0);
        let p = load_policy_from(&path).unwrap();
        assert_eq!(p.persisted_backend(), Some(StorageBackend::File));
    }

    #[test]
    fn setup_duplicate_across_backends_refuses() {
        // The credential already exists in BOTH
        // backends under an unresolved auto: the
        // flow does not guess which copy governs.
        let dir = TestDir::new("duplicate");
        let path = dir.ai("");
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        keyring.preload("main", &envelope());
        file.preload("main", &envelope());
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Approved,
            "main",
            &envelope(),
        );
        assert!(
            matches!(outcome, SetupOutcome::Refused(SetupRefusal::DuplicateAcrossBackends)),
            "got {outcome:?}"
        );
        assert_eq!(keyring.puts.load(Ordering::Relaxed), 0);
        assert_eq!(file.puts.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn setup_partial_pointer_failure_and_duplicate_free_retry() {
        // The policy half of the partial-success
        // matrix: the credential stores into the
        // keyring, but the pointer write refuses
        // (the fixture's [gevcard]-shaped line
        // inside a string makes the table
        // unlocatable). The outcome is PARTIAL,
        // naming both halves; nothing is rolled
        // back. After the file is repaired, the
        // retry recovers the stored credential —
        // the put count is the evidence: it stays
        // at one, and the file backend never
        // receives a copy.
        let dir = TestDir::new("partial-pointer");
        let broken = "system_prompt_extra = \"\"\"\n[gevcard]\n\"\"\"\n[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\n";
        let path = dir.ai(broken);
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            "main",
            &envelope(),
        );
        match outcome {
            SetupOutcome::Partial {
                report,
                pointer_failure,
            } => {
                assert_eq!(report.backend, StorageBackend::Keyring);
                assert_eq!(
                    report.credential,
                    CredentialHalf::Stored(StoreWriteOutcome::Committed)
                );
                assert!(matches!(
                    pointer_failure,
                    PolicyWriteFailure::Refused(PolicyWriteRefusal::AmbiguousShape)
                ));
            }
            other => panic!("expected Partial, got {other:?}"),
        }
        assert_eq!(keyring.holds("main"), Some(envelope()), "the orphan stays stored");
        // Repair the file (the string line goes)
        // and retry the identical setup.
        std::fs::write(&path, PROVIDERS_ONLY).unwrap();
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            "main",
            &envelope(),
        );
        match outcome {
            SetupOutcome::Complete { report, pointer } => {
                assert_eq!(report.backend, StorageBackend::Keyring);
                assert_eq!(report.credential, CredentialHalf::AlreadyStored);
                assert_eq!(pointer, PointerOutcome::Persisted);
            }
            other => panic!("expected Complete on retry, got {other:?}"),
        }
        assert_eq!(
            keyring.puts.load(Ordering::Relaxed),
            1,
            "the retry made no duplicate put"
        );
        assert!(file.is_empty(), "no copy in any other backend");
    }

    #[test]
    fn setup_provider_partial_definition_failure_and_retry() {
        // The definition half of the matrix: the
        // credential stores and the pointer
        // persists, but the definition append is
        // gate-refused (a foreign table after the
        // providers). PARTIAL names the failed
        // half; the credential is an orphan,
        // enumerable by its identifier. Removing
        // the foreign table and retrying completes
        // — the credential is recovered, not
        // duplicated, and the definition appends.
        let dir = TestDir::new("partial-definition");
        let with_foreign = "[[providers]]\nname = \"One\"\nbase_url = \"https://one.example/v1\"\n\n[other]\nx = 1\n";
        let path = dir.ai(with_foreign);
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let provider = Provider {
            name: "Two".to_string(),
            base_url: "https://two.example/v1".to_string(),
            model: "m2".to_string(),
            api_key_env: String::new(),
            auth: AuthMethod::Stored,
            credential: "two-main".to_string(),
        };
        let outcome = setup_stored_provider(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            &provider,
            &envelope(),
        );
        match outcome {
            ProviderSetupOutcome::Partial {
                report,
                pointer_failure,
                definition_failure,
            } => {
                assert_eq!(report.backend, StorageBackend::Keyring);
                assert!(pointer_failure.is_none(), "the pointer landed");
                assert!(matches!(
                    definition_failure,
                    Some(DefinitionFailure::Ineligible)
                ));
            }
            other => panic!("expected Partial, got {other:?}"),
        }
        assert_eq!(
            keyring.holds("two-main"),
            Some(envelope()),
            "the orphaned credential stays stored, enumerable by its id"
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("name = \"Two\""), "no definition was written");
        // The user removes the foreign table; the
        // retry completes every half.
        std::fs::write(
            &path,
            std::fs::read_to_string(&path)
                .unwrap()
                .replace("\n[other]\nx = 1\n", ""),
        )
        .unwrap();
        let outcome = setup_stored_provider(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            &provider,
            &envelope(),
        );
        match outcome {
            ProviderSetupOutcome::Complete {
                report,
                pointer,
                definition,
            } => {
                assert_eq!(report.credential, CredentialHalf::AlreadyStored);
                assert_eq!(pointer, PointerOutcome::AlreadyPersisted);
                assert_eq!(
                    definition,
                    DefinitionHalf::Appended {
                        durability_uncertain: false
                    }
                );
            }
            other => panic!("expected Complete on retry, got {other:?}"),
        }
        assert_eq!(
            keyring.puts.load(Ordering::Relaxed),
            1,
            "the retry made no duplicate put"
        );
        let p = super::super::super::client::AiProviders::from_toml_str(
            &std::fs::read_to_string(&path).unwrap(),
        );
        assert!(p.list.iter().any(|e| e.name == "Two"));
    }

    #[test]
    fn setup_provider_requires_a_stored_provider() {
        let dir = TestDir::new("not-stored");
        let path = dir.ai("");
        let keyring = MemoryStore::default();
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let env_provider = Provider {
            auth: AuthMethod::Env,
            api_key_env: "SOME_KEY".to_string(),
            ..Provider::default_openrouter()
        };
        let outcome = setup_stored_provider(
            &path,
            &stores,
            PlaintextConsent::Approved,
            &env_provider,
            &envelope(),
        );
        assert!(matches!(
            outcome,
            ProviderSetupOutcome::Refused(SetupRefusal::NotAStoredProvider)
        ));
        let referenceless = Provider {
            auth: AuthMethod::Stored,
            credential: String::new(),
            ..Provider::default_openrouter()
        };
        let outcome = setup_stored_provider(
            &path,
            &stores,
            PlaintextConsent::Approved,
            &referenceless,
            &envelope(),
        );
        assert!(matches!(
            outcome,
            ProviderSetupOutcome::Refused(SetupRefusal::NotAStoredProvider)
        ));
        assert!(keyring.is_empty() && file.is_empty());
    }

    /// The blob-limit surfacing (Jojo's
    /// addendum): on Windows, a keyring put
    /// refused as store-integrity while the
    /// envelope exceeds the Credential Manager
    /// blob limit is presented by the setup
    /// surface as the size-limit condition it
    /// is — not as corrupted stored data.
    #[cfg(windows)]
    #[test]
    fn setup_oversized_envelope_is_a_size_limit_on_windows() {
        let dir = TestDir::new("oversized");
        let path = dir.ai("[gevcard]\nstorage = \"keyring\"\n");
        let keyring = MemoryStore::default();
        *keyring.put_error.lock().unwrap() = Some(CredentialError::Integrity);
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let big = CredentialEnvelope::new("https://provider.example", "a".repeat(3000)).unwrap();
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            "main",
            &big,
        );
        assert!(
            matches!(
                outcome,
                SetupOutcome::Refused(SetupRefusal::OversizedEnvelope {
                    backend: StorageBackend::Keyring,
                    limit: 2560,
                })
            ),
            "got {outcome:?}"
        );
    }

    /// The same failure off Windows keeps the
    /// store's own class: the blob limit is a
    /// Windows platform fact, and this envelope
    /// stores without it elsewhere.
    #[cfg(not(windows))]
    #[test]
    fn setup_oversized_envelope_keeps_the_store_class_off_windows() {
        let dir = TestDir::new("oversized-offwin");
        let path = dir.ai("[gevcard]\nstorage = \"keyring\"\n");
        let keyring = MemoryStore::default();
        *keyring.put_error.lock().unwrap() = Some(CredentialError::Integrity);
        let file = MemoryStore::default();
        let stores = stores(&keyring, KeyringPersistence::Persistent, &file);
        let big = CredentialEnvelope::new("https://provider.example", "a".repeat(3000)).unwrap();
        let outcome = setup_store_credential(
            &path,
            &stores,
            PlaintextConsent::Withheld,
            "main",
            &big,
        );
        assert!(
            matches!(
                outcome,
                SetupOutcome::Refused(SetupRefusal::Store(CredentialError::Integrity))
            ),
            "got {outcome:?}"
        );
    }

    // ---------- E4: the installed store ----------

    #[test]
    fn e4_installed_store_follows_the_persisted_policy() {
        // No ai.toml at all: auto with no pointer —
        // no backend is in force yet.
        let dir = TestDir::new("installed-absent");
        assert!(installed_store(&dir.0.join("ai.toml")).unwrap().is_none());
        // An ai.toml with no [gevcard] table: same.
        let dir = TestDir::new("installed-notable");
        let ai = dir.ai("model = \"m\"\n");
        assert!(installed_store(&ai).unwrap().is_none());
        // Explicit file policy: a working file
        // store over the gevcard.toml beside the
        // ai.toml — a put/get round-trip through
        // the installed handle proves the location.
        let dir = TestDir::new("installed-file");
        let ai = dir.ai("[gevcard]\nstorage = \"file\"\n");
        let store = installed_store(&ai).unwrap().expect("a file store");
        let env = CredentialEnvelope::new("https://x.example", "sk-x").unwrap();
        assert_eq!(
            store.put_credential("c1", &env),
            Ok(StoreWriteOutcome::Committed)
        );
        assert_eq!(store.get_credential("c1"), Ok(env));
        assert!(dir.0.join("gevcard.toml").is_file());
        // The persisted pointer alone (auto +
        // backend) selects the same backend.
        let dir = TestDir::new("installed-pointer");
        let ai = dir.ai("[gevcard]\nstorage = \"auto\"\nbackend = \"file\"\n");
        assert!(installed_store(&ai).unwrap().is_some());
    }

    #[test]
    fn e4_installed_store_refuses_a_conflicted_or_unknown_policy() {
        // Explicit policy vs persisted pointer
        // disagreement: the PolicyError itself —
        // no store, no silent downgrade to the
        // other backend. (Matched, not unwrapped:
        // the Ok side is a trait object and has no
        // Debug.)
        let dir = TestDir::new("installed-conflict");
        let ai = dir.ai("[gevcard]\nstorage = \"file\"\nbackend = \"keyring\"\n");
        match installed_store(&ai) {
            Err(e) => assert_eq!(
                e,
                PolicyError::ConflictingBackend {
                    policy: StoragePolicy::File,
                    persisted: StorageBackend::Keyring,
                }
            ),
            Ok(_) => panic!("a conflicted policy must not install a store"),
        }
        // An unrecognized storage value is an
        // explicit error, never a default.
        let dir = TestDir::new("installed-unknown");
        let ai = dir.ai("[gevcard]\nstorage = \"vault\"\n");
        match installed_store(&ai) {
            Err(e) => assert_eq!(e, PolicyError::UnrecognizedStorage("vault".to_string())),
            Ok(_) => panic!("an unrecognized policy must not install a store"),
        }
    }
}

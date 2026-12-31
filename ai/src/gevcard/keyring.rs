//! gevcard keyring backend (A6e-E2): native OS
//! credential storage behind the engine's
//! `CredentialStore` contract ([`super::super::client`]),
//! via the `keyring` crate (4.2.0, the D1 record's
//! provisional candidate) and its core library
//! `keyring-core` (1.1.0).
//!
//! **E2 scope, stated plainly:** this backend is
//! NOT installed in any host and NOT consulted by
//! the resolver — `resolve_key_outcome` still
//! resolves `stored` providers against no store,
//! so they refuse as store-unavailable exactly as
//! in A6d and E1. E2 delivers the backend, the
//! shared contract suite passing against the
//! crate's mock store, and the platform
//! characterization below; policy resolution is
//! E3 and live resolver wiring is E4.
//!
//! ## Which store, on which platform
//!
//! The backend is built over a `keyring-core`
//! credential store. [`KeyringCredentialStore::new`]
//! adopts the platform store the `keyring` facade
//! selects and initializes (its `v1` mode):
//!
//! - **Windows:** the Windows Credential Manager
//!   (`windows-native-keyring-store`).
//! - **macOS:** the login Keychain
//!   (`apple-native-keyring-store`, keychain
//!   flavor).
//! - **Linux and other unix:** the Secret Service
//!   over D-Bus (`zbus-secret-service-keyring-store`),
//!   items in the default (login) collection.
//!
//! **There is no kernel-keyring fallback in this
//! configuration.** The crate's kernel-keyring
//! store (`linux-keyutils-keyring-store`) is not
//! part of the facade's `v1` store set — it is
//! reachable only through the crate's `cli`
//! feature set or by linking that store directly,
//! neither of which this backend does. Where no
//! Secret Service exists (headless servers, SSH
//! sessions, containers, much of WSL), the
//! platform store fails to initialize and every
//! operation on this backend reports
//! [`CredentialError::Unavailable`]. That is the
//! D1 record's no-silent-substitution rule
//! holding by construction: the backend never
//! falls back to session-scoped storage and
//! presents it as persistent credential storage.
//!
//! ## Persistence, surfaced
//!
//! All three platform stores above report
//! `UntilDelete` persistence — durable, on-disk,
//! OS-managed storage that survives until the
//! credential is deleted — and [`KeyringCredentialStore::persistence`]
//! surfaces the mapped property
//! ([`KeyringPersistence::Persistent`]) so the
//! E3/E4 policy code can refuse to present
//! anything less as persistent storage. The
//! crate's mock store reports process-only
//! persistence, and the mapping says so
//! ([`KeyringPersistence::ProcessOnly`]); a
//! store that would not survive the session
//! maps to [`KeyringPersistence::SessionScoped`].
//! The property is part of the backend's
//! surface, never a silent behavior.
//!
//! ## Service and username mapping
//!
//! Every entry lives under the service namespace
//! `gevcard`; the entry's username is the stable
//! credential identifier (D7). Per platform:
//!
//! - **Windows:** a generic credential whose
//!   target name is `<identifier>.gevcard` (the
//!   store's default composition: user, `.`
//!   delimiter, service), persisted with
//!   `CRED_PERSIST_ENTERPRISE`.
//! - **macOS:** a generic-password Keychain item
//!   with service `gevcard` and the identifier as
//!   its account.
//! - **Linux:** a Secret Service item in the
//!   default collection with attributes
//!   `service = gevcard`, `username =
//!   <identifier>`, labelled `keyring:<identifier>@gevcard`.
//!
//! ## The stored value: the E1 envelope
//!
//! The entry's value is the E1 envelope (bound
//! origin + secret) encoded as one JSON object,
//! `{"v":1,"origin":…,"secret":…}`, written and
//! read as secret bytes (`set_secret` /
//! `get_secret`). A stored value that is not
//! this shape — unparseable, a different
//! version, non-UTF-8, or failing envelope
//! validation — is a store-integrity failure
//! ([`CredentialError::Integrity`]), never
//! absent: something IS stored under the
//! identifier, and calling it absent would
//! invite a later flow to overwrite a credential
//! the user still has.
//!
//! ## Size limits
//!
//! Windows Credential Manager enforces
//! `CRED_MAX_CREDENTIAL_BLOB_SIZE` — **2560
//! bytes** — on the credential blob, and the
//! Windows store validates the secret against
//! it before writing, failing with the crate's
//! `TooLong` error. The encoded envelope must
//! therefore fit in 2560 bytes on Windows: the
//! JSON framing costs ~30 bytes, so the bound
//! origin and secret together have ~2.5 KB —
//! far above any realistic API key and origin,
//! but a hard platform ceiling: an envelope
//! past it fails the put on Windows as
//! [`CredentialError::Integrity`] (the `TooLong`
//! mapping below) while the same envelope stores
//! fine on Linux and macOS, which have no
//! comparable small limit. The divergence is a
//! platform fact, recorded here rather than
//! normalized away. (The Windows username limit,
//! 512 characters, binds credential identifiers
//! the same way.) The Integrity class at this
//! boundary is the E1 taxonomy's payload-free
//! shape; the E3 setup surface re-presents the
//! oversized case as a size-limit condition via
//! [`exceeds_windows_blob_limit`] — an oversized
//! envelope is not corrupted data, and no
//! surface above this backend may call it that
//! (Jojo's blob-limit addendum, 2026-12-07).
//!
//! ## Failure-class mapping
//!
//! The crate's errors map onto the contract's
//! classes by variant, in [`map_keyring_error`]:
//!
//! | keyring-core `Error` | contract class |
//! |---|---|
//! | `NoEntry` | Absent |
//! | `NoStorageAccess` | Denied |
//! | `NoDefaultStore`, `PlatformFailure`, `NotSupportedByStore` | Unavailable |
//! | `BadEncoding`, `BadDataFormat`, `BadStoreFormat` | Integrity |
//! | `TooLong`, `Invalid`, `Ambiguous` | Integrity |
//!
//! `TooLong` / `Invalid` are Integrity because
//! they are deterministic properties of the
//! value or identifier offered to the store,
//! not of the store's health; `Ambiguous`
//! (more than one stored credential matches the
//! identifier) is a store-state integrity fact.
//! The mapping matches on the variant tag only:
//! the crate's error values are dropped, never
//! formatted into our surface — some of them
//! carry stored bytes (e.g. `BadEncoding`), and
//! the contract's errors are payload-free by
//! construction (the E1 rule).
//!
//! **Named platform limitations (E4 inherits
//! these):**
//!
//! - **Cancelled is not distinguishable through
//!   keyring 4.2.0.** The crate's taxonomy has
//!   no cancellation variant. A dismissed macOS
//!   Keychain prompt (`errSecUserCanceled`,
//!   −128) is not specially mapped by the Apple
//!   store and surfaces as `PlatformFailure` →
//!   Unavailable here; a dismissed Secret
//!   Service prompt surfaces as `NoStorageAccess`
//!   → Denied; the Windows generic-credential
//!   path presents no prompt. A user cancelling
//!   a store prompt therefore never produces
//!   [`CredentialError::Cancelled`] from this
//!   backend. The class remains reachable from
//!   the file backend's taxonomy and from future
//!   stores; this backend does not fabricate it.
//! - **Windows access-denied collapses into
//!   Unavailable.** The Windows store maps only
//!   `ERROR_NOT_FOUND` → `NoEntry` and
//!   `ERROR_NO_SUCH_LOGON_SESSION` →
//!   `NoStorageAccess`; an OS access-denied
//!   surfaces as `PlatformFailure`. Denied is
//!   reachable on Windows only through the
//!   no-logon-session class.
//! - **Linux prompt/locked states read as
//!   Denied.** The Secret Service store maps its
//!   Locked, NoResult and Prompt errors to
//!   `NoStorageAccess` wholesale.
//!
//! ## Write verification and deletion
//!
//! A put reports [`StoreWriteOutcome::Committed`]
//! only after the written entry reads back
//! byte-equal inside the same operation — the
//! D1 verify-before-success rule, as with the
//! file backend. A read-back that cannot be
//! performed, or that disagrees, is
//! [`StoreWriteOutcome::CommittedUnconfirmed`]:
//! the platform accepted the write, and this
//! backend will not claim either a clean success
//! or a failure that denies the write happened.
//! Delete verifies the same way (absence read
//! back → [`StoreDeleteOutcome::Deleted`];
//! anything else → `DeletedUnconfirmed`; an
//! entry that was never there → `AlreadyAbsent`).
//!
//! Deletion is **logical** deletion: the entry
//! is removed from the platform store. No claim
//! of physical secure erasure is made — the
//! platform store's media behavior is the OS's,
//! not this backend's.
//!
//! ## Concurrency
//!
//! The backend holds no mutable state of its
//! own; each operation builds a fresh entry
//! against the shared platform store and makes
//! independent platform calls. There is no
//! cross-operation atomicity and no lock: two
//! concurrent puts of the same identifier are
//! last-writer-wins in the platform store, and
//! a verification read-back racing another
//! writer can disagree — which is exactly the
//! committed-but-unconfirmed outcome, never a
//! false clean success. Disjoint identifiers
//! are independent entries and proceed in
//! parallel. (The Windows store additionally
//! documents that operations on the same entry
//! from different threads do not reliably
//! sequence in initiation order — one more
//! reason same-identifier writes are a
//! management-plane concern, serialized by the
//! flows above this contract, not by the store.)

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::super::client::{
    CredentialEnvelope, CredentialError, CredentialStore, StoreDeleteOutcome, StoreError,
    StoreWriteOutcome,
};
use super::validate_id;

/// The keyring service namespace every gevcard
/// entry lives under (the D1 record).
const SERVICE: &str = "gevcard";

/// The keyring service namespace for one
/// configuration directory (A9.1a). Native
/// credential storage is global to the user
/// account — it does NOT follow the
/// configuration directory the way the file
/// backend does — so separated installations
/// (stable vs development) would silently share
/// one credential namespace if the service were
/// constant. The rule: the DEFAULT configuration
/// directory keeps the historical [`SERVICE`]
/// name, so existing stored credentials stay
/// reachable; any other configuration directory
/// gets `gevcard-<16 hex>` where the suffix is
/// the FNV-1a-64 hash of the directory's path
/// string — deterministic across runs and
/// processes, distinct per directory, and
/// computable by every host from the same
/// `ai.toml` location.
pub fn service_name_for_config_dir(
    dir: &std::path::Path,
    default_dir: Option<&std::path::Path>,
) -> String {
    // The daemon passes its canonical root, which can have a verbatim prefix
    // on Windows. Both spellings of the default must find existing credentials.
    if default_dir.is_some_and(|default| {
        dir == default
            || default
                .canonicalize()
                .is_ok_and(|canonical| dir == canonical)
    }) {
        return SERVICE.to_string();
    }
    let text = dir.to_string_lossy();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{SERVICE}-{hash:016x}")
}

/// The envelope encoding version. A stored
/// value carrying any other version is an
/// integrity failure, not a guess.
const ENVELOPE_VERSION: u32 = 1;

/// The wire shape of one stored envelope (see
/// the module docs). Private: the encoding is
/// this backend's own business; the contract
/// speaks envelopes.
#[derive(Serialize, Deserialize)]
struct EnvelopeWire {
    v: u32,
    origin: String,
    secret: String,
}

fn encode_envelope(envelope: &CredentialEnvelope) -> Result<String, CredentialError> {
    serde_json::to_string(&EnvelopeWire {
        v: ENVELOPE_VERSION,
        origin: envelope.origin().to_string(),
        secret: envelope.secret().as_str().to_string(),
    })
    .map_err(|_| CredentialError::Integrity)
}

fn decode_envelope(text: &str) -> Result<CredentialEnvelope, CredentialError> {
    let wire: EnvelopeWire = serde_json::from_str(text).map_err(|_| CredentialError::Integrity)?;
    if wire.v != ENVELOPE_VERSION {
        return Err(CredentialError::Integrity);
    }
    CredentialEnvelope::new(wire.origin, wire.secret)
}

/// The Windows Credential Manager blob limit
/// (`CRED_MAX_CREDENTIAL_BLOB_SIZE`): the largest
/// credential blob the Windows store accepts
/// (see the module docs' Size limits section).
pub const WINDOWS_CREDENTIAL_BLOB_LIMIT: usize = 2560;

/// Whether `envelope`, encoded exactly as this
/// backend stores it, exceeds the Windows blob
/// limit — the fact the E3 setup surface needs
/// to present an oversized-envelope put refusal
/// as the size-limit condition it is (Jojo's
/// blob-limit addendum) rather than as corrupted
/// stored data: at this backend's boundary the
/// refusal stays in the payload-free Integrity
/// class (the E1 taxonomy), but a caller that
/// can see the envelope is oversized must not
/// describe the failure as corruption.
pub fn exceeds_windows_blob_limit(envelope: &CredentialEnvelope) -> bool {
    match encode_envelope(envelope) {
        Ok(encoded) => encoded.len() > WINDOWS_CREDENTIAL_BLOB_LIMIT,
        Err(_) => false,
    }
}

/// How long credentials in the backing store
/// live — the surfaced persistence property
/// (see the module docs). Mapped from the
/// crate's own persistence descriptor; the
/// variants this backend's platforms produce
/// are `Persistent` (all three native stores)
/// and `ProcessOnly` (the crate's mock).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyringPersistence {
    /// Stored on disk under OS management;
    /// survives until the credential is deleted.
    Persistent,
    /// Survives at most the user's session (or
    /// the machine's uptime): must never be
    /// presented as persistent storage.
    SessionScoped,
    /// Lives only in process (or entry) memory.
    ProcessOnly,
    /// The store does not say, or there is no
    /// store.
    Unspecified,
}

fn map_persistence(persistence: keyring_core::CredentialPersistence) -> KeyringPersistence {
    use keyring_core::CredentialPersistence as P;
    match persistence {
        P::UntilDelete => KeyringPersistence::Persistent,
        P::UntilLogout | P::UntilReboot => KeyringPersistence::SessionScoped,
        P::EntryOnly | P::ProcessOnly => KeyringPersistence::ProcessOnly,
        _ => KeyringPersistence::Unspecified,
    }
}

/// Map a keyring-core error onto the contract's
/// failure classes (the module docs' table).
/// Matches on the variant tag only — the
/// crate's error values, some of which carry
/// stored bytes, are dropped here and never
/// reach an error surface, a log, or a
/// diagnostic.
fn map_keyring_error(error: keyring_core::Error) -> CredentialError {
    use keyring_core::Error as K;
    match error {
        K::NoEntry => CredentialError::Absent,
        K::NoStorageAccess(_) => CredentialError::Denied,
        K::NoDefaultStore | K::PlatformFailure(_) | K::NotSupportedByStore(_) => {
            CredentialError::Unavailable
        }
        K::BadEncoding(_) | K::BadDataFormat(..) | K::BadStoreFormat(_) => {
            CredentialError::Integrity
        }
        K::TooLong(..) | K::Invalid(..) | K::Ambiguous(_) => CredentialError::Integrity,
        _ => CredentialError::Unavailable,
    }
}

/// The gevcard keyring backend: the platform
/// credential store (or, in tests, the crate's
/// mock) behind the `CredentialStore` contract.
/// Construct with [`KeyringCredentialStore::new`]
/// (the platform store the `keyring` facade
/// selects) or [`KeyringCredentialStore::with_store`]
/// (an explicit keyring-core store).
pub struct KeyringCredentialStore {
    /// The backing store, or `None` when the
    /// platform store could not be initialized
    /// (no Secret Service session, an unsupported
    /// platform): every operation then reports
    /// `Unavailable`, the store-level fact.
    store: Option<Arc<keyring_core::CredentialStore>>,
    /// The service namespace entries are built
    /// under: [`SERVICE`] for the default
    /// configuration directory, a derived
    /// namespace for any other (see
    /// [`service_name_for_config_dir`]).
    service: String,
    /// Test-only fault injection: pretend the
    /// verification read disagrees, to pin the
    /// committed-but-unconfirmed outcome (the
    /// file backend's pattern).
    #[cfg(test)]
    inject_verification_failure: bool,
}

impl KeyringCredentialStore {
    /// A backend over the platform store the
    /// `keyring` facade selects for this
    /// platform (see the module docs). Forcing
    /// the facade's one-time initialization is
    /// this constructor's one global effect: the
    /// facade installs its platform store as the
    /// keyring-core default, and this backend
    /// adopts that store. When initialization
    /// failed, the backend holds no store and
    /// reports `Unavailable` for every operation.
    pub fn new() -> KeyringCredentialStore {
        let store = if keyring::Entry::store_status().is_ok() {
            keyring_core::get_default_store()
        } else {
            None
        };
        KeyringCredentialStore {
            store,
            service: SERVICE.to_string(),
            #[cfg(test)]
            inject_verification_failure: false,
        }
    }

    /// A backend over the platform store, with
    /// the service namespace derived from the
    /// configuration directory that owns the
    /// `ai.toml` at `ai_path` (A9.1a): the
    /// construction hosts use, so a development
    /// installation's native credentials live in
    /// their own namespace and the default
    /// installation keeps the historical one.
    /// The default directory is resolved through
    /// the shared paths chain under the real
    /// environment.
    pub fn for_ai_path(ai_path: &std::path::Path) -> KeyringCredentialStore {
        let mut store = Self::new();
        let dir = ai_path.parent().unwrap_or_else(|| std::path::Path::new(""));
        let default = crate::paths::config_dir_with(&|name| std::env::var_os(name));
        store.service = service_name_for_config_dir(dir, default.as_deref());
        store
    }

    /// A backend over an explicit keyring-core
    /// store — the construction the contract
    /// suite uses with the crate's mock store,
    /// and the construction a future host with
    /// its own store selection would use. No
    /// process-global state is touched.
    pub fn with_store(store: Arc<keyring_core::CredentialStore>) -> KeyringCredentialStore {
        KeyringCredentialStore {
            store: Some(store),
            service: SERVICE.to_string(),
            #[cfg(test)]
            inject_verification_failure: false,
        }
    }

    /// A backend over an explicit store with an
    /// explicit service namespace — the
    /// construction the isolation tests use to
    /// prove two configuration directories do not
    /// share native credentials.
    pub fn with_store_and_service(
        store: Arc<keyring_core::CredentialStore>,
        service: String,
    ) -> KeyringCredentialStore {
        KeyringCredentialStore {
            store: Some(store),
            service,
            #[cfg(test)]
            inject_verification_failure: false,
        }
    }

    /// The service namespace this backend builds
    /// its entries under.
    pub fn service_name(&self) -> &str {
        &self.service
    }

    /// The backing store's persistence property
    /// (see the module docs): what E3/E4 consult
    /// before presenting this backend as
    /// persistent credential storage.
    pub fn persistence(&self) -> KeyringPersistence {
        match &self.store {
            Some(store) => map_persistence(store.persistence()),
            None => KeyringPersistence::Unspecified,
        }
    }

    /// Build the entry for one credential
    /// identifier in the backing store.
    fn entry(&self, credential: &str) -> Result<keyring_core::Entry, CredentialError> {
        let store = self.store.as_ref().ok_or(CredentialError::Unavailable)?;
        keyring_core::Entry::new_in_store(store, &self.service, credential)
            .map_err(map_keyring_error)
    }
}

impl Default for KeyringCredentialStore {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for KeyringCredentialStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Hand-written, like the secret-bearing
        // types: the persistence property is the
        // only fact this surface states. The
        // backing store's own Debug is never
        // delegated to.
        f.debug_struct("KeyringCredentialStore")
            .field("persistence", &self.persistence())
            .finish_non_exhaustive()
    }
}

impl CredentialStore for KeyringCredentialStore {
    fn resolve_credential(&self, credential: &str) -> Result<String, StoreError> {
        // The A6d resolver-facing shape. The E1/E2
        // interim fold (integrity surfacing here
        // as Unavailable, because the A6d taxonomy
        // had no integrity class) is retired in
        // E4, for this backend as for the file
        // backend: `StoreError` carries the
        // integrity class now. (The live send
        // path reads the envelope through
        // `get_credential` directly — see
        // `client::resolve_key_live`.)
        match self.get_credential(credential) {
            Ok(envelope) => Ok(envelope.secret().as_str().to_string()),
            Err(CredentialError::Absent) => Err(StoreError::Absent),
            Err(CredentialError::Denied) => Err(StoreError::Denied),
            Err(CredentialError::Cancelled) => Err(StoreError::Cancelled),
            Err(CredentialError::Unavailable) => Err(StoreError::Unavailable),
            Err(CredentialError::Integrity) => Err(StoreError::Integrity),
        }
    }

    fn get_credential(&self, credential: &str) -> Result<CredentialEnvelope, CredentialError> {
        validate_id(credential)?;
        let entry = self.entry(credential)?;
        let bytes = entry.get_secret().map_err(map_keyring_error)?;
        let text = String::from_utf8(bytes).map_err(|_| CredentialError::Integrity)?;
        decode_envelope(&text)
    }

    fn put_credential(
        &self,
        credential: &str,
        envelope: &CredentialEnvelope,
    ) -> Result<StoreWriteOutcome, CredentialError> {
        validate_id(credential)?;
        let encoded = encode_envelope(envelope)?;
        let entry = self.entry(credential)?;
        entry
            .set_secret(encoded.as_bytes())
            .map_err(map_keyring_error)?;
        // Write-verify-before-success (D1): the
        // write is a clean success only once the
        // entry reads back byte-equal. A read-back
        // that errors or disagrees leaves the
        // write committed but unconfirmed — the
        // platform accepted it, and no outcome
        // here claims otherwise in either
        // direction.
        #[cfg(test)]
        if self.inject_verification_failure {
            return Ok(StoreWriteOutcome::CommittedUnconfirmed);
        }
        match entry.get_secret() {
            Ok(bytes) if bytes == encoded.as_bytes() => Ok(StoreWriteOutcome::Committed),
            _ => Ok(StoreWriteOutcome::CommittedUnconfirmed),
        }
    }

    fn delete_credential(&self, credential: &str) -> Result<StoreDeleteOutcome, CredentialError> {
        validate_id(credential)?;
        let entry = self.entry(credential)?;
        match entry.delete_credential() {
            Ok(()) => {}
            Err(keyring_core::Error::NoEntry) => return Ok(StoreDeleteOutcome::AlreadyAbsent),
            Err(e) => return Err(map_keyring_error(e)),
        }
        #[cfg(test)]
        if self.inject_verification_failure {
            return Ok(StoreDeleteOutcome::DeletedUnconfirmed);
        }
        match entry.get_secret() {
            Err(keyring_core::Error::NoEntry) => Ok(StoreDeleteOutcome::Deleted),
            _ => Ok(StoreDeleteOutcome::DeletedUnconfirmed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::run_contract_suite;
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A backend over a fresh mock store, plus
    /// the mock store itself for direct entry
    /// manipulation (staging raw values beneath
    /// the backend).
    fn mock_backend() -> (KeyringCredentialStore, Arc<keyring_core::CredentialStore>) {
        let mock: Arc<keyring_core::CredentialStore> =
            keyring_core::mock::Store::new().unwrap();
        (KeyringCredentialStore::with_store(mock.clone()), mock)
    }

    fn envelope(origin: &str, secret: &str) -> CredentialEnvelope {
        CredentialEnvelope::new(origin, secret).unwrap()
    }

    /// The checkpoint's centerpiece: the shared
    /// E1 contract suite, unchanged, against the
    /// crate's mock store. No real keyring is
    /// touched.
    #[test]
    fn contract_suite_keyring_mock() {
        let (store, _mock) = mock_backend();
        run_contract_suite(&store);
    }

    /// The failure-class mapping, variant by
    /// variant — and the named limitation pinned
    /// with it: no keyring-core error maps to
    /// Cancelled, because the crate's taxonomy
    /// has no cancellation to map (see the
    /// module docs).
    #[test]
    fn keyring_error_classes_map_with_fidelity() {
        use keyring_core::Error as K;
        let platform = || -> Box<dyn std::error::Error + Send + Sync> {
            Box::new(std::io::Error::other("fixture platform error"))
        };
        let cases: Vec<(K, CredentialError)> = vec![
            (K::NoEntry, CredentialError::Absent),
            (K::NoStorageAccess(platform()), CredentialError::Denied),
            (K::NoDefaultStore, CredentialError::Unavailable),
            (K::PlatformFailure(platform()), CredentialError::Unavailable),
            (
                K::NotSupportedByStore("fixture".to_string()),
                CredentialError::Unavailable,
            ),
            (K::BadEncoding(vec![0xff]), CredentialError::Integrity),
            (
                K::BadDataFormat(vec![0xff], platform()),
                CredentialError::Integrity,
            ),
            (
                K::BadStoreFormat("fixture".to_string()),
                CredentialError::Integrity,
            ),
            (
                K::TooLong("secret".to_string(), 2560),
                CredentialError::Integrity,
            ),
            (
                K::Invalid("user".to_string(), "fixture".to_string()),
                CredentialError::Integrity,
            ),
            (K::Ambiguous(Vec::new()), CredentialError::Integrity),
        ];
        for (error, want) in cases {
            let got = map_keyring_error(error);
            assert_eq!(got, want);
            assert_ne!(
                got,
                CredentialError::Cancelled,
                "keyring 4.2.0 exposes no cancellation to map"
            );
        }
    }

    /// A value stored beneath the backend that
    /// is not the envelope — another tool's
    /// password under the same namespace, a
    /// corrupted entry, raw non-UTF-8 bytes —
    /// is an integrity failure, never absent.
    #[test]
    fn keyring_unparseable_stored_value_is_integrity() {
        let (store, mock) = mock_backend();
        let raw = keyring_core::Entry::new_in_store(&mock, SERVICE, "raw-main").unwrap();
        raw.set_secret(b"not an envelope").unwrap();
        assert_eq!(
            store.get_credential("raw-main"),
            Err(CredentialError::Integrity)
        );
        raw.set_secret(&[0xff, 0xfe]).unwrap();
        assert_eq!(
            store.get_credential("raw-main"),
            Err(CredentialError::Integrity)
        );
        raw.set_secret(br#"{"v":99,"origin":"https://a.example","secret":"fixture-secret"}"#)
            .unwrap();
        assert_eq!(
            store.get_credential("raw-main"),
            Err(CredentialError::Integrity),
            "an envelope of another version is not this backend's value"
        );
    }

    /// The committed-but-unconfirmed outcomes,
    /// fault-injected (the file backend's
    /// pattern): the write DID land — a healthy
    /// backend over the same store reads it —
    /// but its verification could not be
    /// confirmed, and the outcome says exactly
    /// that.
    #[test]
    fn keyring_verification_failure_is_unconfirmed() {
        let (mut store, mock) = mock_backend();
        store.inject_verification_failure = true;
        let env = envelope("https://a.example", "fixture-secret-unconfirmed");
        assert_eq!(
            store.put_credential("unconfirmed-main", &env),
            Ok(StoreWriteOutcome::CommittedUnconfirmed)
        );
        let healthy = KeyringCredentialStore::with_store(mock.clone());
        assert_eq!(healthy.get_credential("unconfirmed-main"), Ok(env));
        assert_eq!(
            store.delete_credential("unconfirmed-main"),
            Ok(StoreDeleteOutcome::DeletedUnconfirmed)
        );
        assert_eq!(
            healthy.get_credential("unconfirmed-main"),
            Err(CredentialError::Absent),
            "the delete landed too — only its confirmation was missing"
        );
    }

    /// The surfaced persistence property: the
    /// mock store is process-only and the
    /// backend says so — the no-silent
    /// session-scoped rule, pinned at the
    /// surface E3/E4 will consume. A backend
    /// holding no store reports Unspecified and
    /// answers every operation Unavailable.
    #[test]
    fn keyring_persistence_is_surfaced_not_silent() {
        let (store, _mock) = mock_backend();
        assert_eq!(store.persistence(), KeyringPersistence::ProcessOnly);
        let storeless = KeyringCredentialStore {
            store: None,
            service: SERVICE.to_string(),
            inject_verification_failure: false,
        };
        assert_eq!(storeless.persistence(), KeyringPersistence::Unspecified);
        assert_eq!(
            storeless.get_credential("anything"),
            Err(CredentialError::Unavailable)
        );
        assert_eq!(
            storeless.put_credential("anything", &envelope("https://a.example", "fixture")),
            Err(CredentialError::Unavailable)
        );
        assert_eq!(
            storeless.delete_credential("anything"),
            Err(CredentialError::Unavailable)
        );
    }

    /// Concurrency characterization against the
    /// mock: disjoint identifiers proceed
    /// independently and every verified commit
    /// is clean; same-identifier writers race
    /// last-writer-wins, and a raced verification
    /// surfaces as the unconfirmed outcome —
    /// never an error, never a false clean
    /// success claim about a value that lost.
    #[test]
    fn keyring_concurrent_mock_access() {
        let (store, _mock) = mock_backend();
        let store = Arc::new(store);
        let mut handles = Vec::new();
        for t in 0..4 {
            let shared = store.clone();
            handles.push(std::thread::spawn(move || {
                let own = format!("cred-thread-{t}");
                let env = envelope("https://a.example", &format!("fixture-secret-{t}"));
                assert_eq!(
                    shared.put_credential(&own, &env),
                    Ok(StoreWriteOutcome::Committed)
                );
                assert_eq!(shared.get_credential(&own), Ok(env));
                for i in 0..8 {
                    let raced = envelope(
                        "https://race.example",
                        &format!("fixture-secret-race-{t}-{i}"),
                    );
                    let outcome = shared.put_credential("cred-shared", &raced).unwrap();
                    assert!(
                        matches!(
                            outcome,
                            StoreWriteOutcome::Committed
                                | StoreWriteOutcome::CommittedUnconfirmed
                        ),
                        "a raced put is committed, clean or unconfirmed: {outcome:?}"
                    );
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let winner = store.get_credential("cred-shared").unwrap();
        assert_eq!(winner.origin(), "https://race.example");
        assert!(
            winner.secret().as_str().starts_with("fixture-secret-race-"),
            "the surviving value is one of the raced writes"
        );
    }

    /// The blob-limit measure the E3 setup
    /// surface classifies by: it measures the
    /// envelope as this backend encodes it,
    /// against the documented Windows limit.
    #[test]
    fn exceeds_windows_blob_limit_measures_the_encoded_envelope() {
        assert_eq!(WINDOWS_CREDENTIAL_BLOB_LIMIT, 2560);
        assert!(!exceeds_windows_blob_limit(&envelope(
            "https://a.example",
            "fixture-secret"
        )));
        let big = CredentialEnvelope::new("https://a.example", "a".repeat(3000)).unwrap();
        assert!(exceeds_windows_blob_limit(&big));
    }

    /// The opt-in native smoke test (Jojo's E2
    /// amendment): off unless
    /// `GEV_GEVCARD_KEYRING_SMOKE` is set, so
    /// the default suite never touches a real
    /// keyring. Uses one uniquely named,
    /// disposable credential under the gevcard
    /// namespace and deletes it in all outcomes
    /// — a leaked test credential is a failure.
    /// It stages the failure classes the
    /// platform allows (Absent, and Unavailable
    /// where no store exists) and records the
    /// rest as not stageable rather than faking
    /// them: Denied needs the OS to refuse our
    /// own store access, and Cancelled needs a
    /// human dismissing a prompt.
    ///
    /// The round-trip includes a process-restart
    /// leg (Jojo's E2 acceptance condition): after
    /// the put, a fresh process — this same test
    /// binary re-invoked with the child env set,
    /// the suite's established child pattern —
    /// must resolve the credential, proving the
    /// value survives outside the writing
    /// process before the parent deletes it.
    #[test]
    fn keyring_native_smoke_opt_in() {
        const SMOKE_ENV: &str = "GEV_GEVCARD_KEYRING_SMOKE";
        const SMOKE_CHILD_ENV: &str = "GEV_GEVCARD_KEYRING_SMOKE_CHILD";
        if std::env::var_os(SMOKE_ENV).is_none() {
            return;
        }
        // The child leg of the restart check:
        // resolve the credential the parent
        // wrote, in a process that never wrote
        // it. The child deletes nothing — the
        // parent owns the lifecycle.
        if let Ok(child_id) = std::env::var(SMOKE_CHILD_ENV) {
            let store = KeyringCredentialStore::new();
            assert_eq!(
                store.resolve_credential(&child_id),
                Ok("smoke-secret-disposable".to_string()),
                "the restart-leg child must resolve the parent's credential"
            );
            eprintln!("keyring smoke: restart-leg child resolved id {child_id}");
            return;
        }
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = format!(
            "smoke-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let store = KeyringCredentialStore::new();
        eprintln!(
            "keyring smoke: persistence {:?} for id {id}",
            store.persistence()
        );
        // Cleanup runs in ALL outcomes: the
        // guard's drop makes a best-effort
        // delete, and the explicit absence check
        // at the end turns a leak into a failure.
        struct Cleanup<'a> {
            store: &'a KeyringCredentialStore,
            id: &'a str,
        }
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.store.delete_credential(self.id);
            }
        }
        let cleanup = Cleanup { store: &store, id: &id };
        match store.get_credential(&id) {
            Err(CredentialError::Unavailable) => {
                // No working native store on this
                // platform/session: the Unavailable
                // class is staged and correctly
                // reported; nothing else can be.
                eprintln!(
                    "keyring smoke: native store unavailable here; \
                     staged: Unavailable; not stageable: Absent, Denied, Cancelled"
                );
                return;
            }
            Err(CredentialError::Absent) => {
                eprintln!("keyring smoke: staged: Absent");
            }
            other => {
                panic!("keyring smoke: probe of a fresh id gave {other:?}, expected Absent")
            }
        }
        let env = envelope("https://smoke.invalid", "smoke-secret-disposable");
        assert_eq!(
            store.put_credential(&id, &env),
            Ok(StoreWriteOutcome::Committed),
            "a healthy native store verifies its writes"
        );
        assert_eq!(store.get_credential(&id), Ok(env));
        assert_eq!(
            store.resolve_credential(&id),
            Ok("smoke-secret-disposable".to_string())
        );
        // Process-restart leg: a fresh process
        // must resolve the credential before it
        // is deleted here.
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "gevcard::keyring::tests::keyring_native_smoke_opt_in",
                "--test-threads=1",
                "--nocapture",
            ])
            .env(SMOKE_CHILD_ENV, &id)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "keyring smoke: the restart-leg child failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        eprintln!("keyring smoke: process-restart leg verified by a fresh process");
        assert_eq!(
            store.delete_credential(&id),
            Ok(StoreDeleteOutcome::Deleted)
        );
        assert_eq!(
            store.delete_credential(&id),
            Ok(StoreDeleteOutcome::AlreadyAbsent)
        );
        eprintln!(
            "keyring smoke: round-trip complete; \
             not stageable on any platform here: Denied, Cancelled"
        );
        drop(cleanup);
        assert_eq!(
            store.get_credential(&id),
            Err(CredentialError::Absent),
            "the smoke credential must not leak"
        );
    }

    /// A9.1a: the service namespace derivation —
    /// the default configuration directory keeps
    /// the historical namespace (existing stored
    /// credentials stay reachable), any other
    /// directory gets its own stable namespace.
    #[test]
    fn service_name_derivation() {
        use std::path::Path;
        let default = Path::new("/home/tester/.config/gev");
        assert_eq!(
            service_name_for_config_dir(default, Some(default)),
            "gevcard"
        );
        let dev = Path::new("/home/tester/.config/gev-dev");
        let dev_name = service_name_for_config_dir(dev, Some(default));
        assert!(dev_name.starts_with("gevcard-"), "{dev_name}");
        assert_eq!(dev_name.len(), "gevcard-".len() + 16);
        // Deterministic and distinct per directory.
        assert_eq!(dev_name, service_name_for_config_dir(dev, Some(default)));
        assert_ne!(
            dev_name,
            service_name_for_config_dir(
                Path::new("/home/tester/.config/gev-other"),
                Some(default)
            )
        );
    }

    #[cfg(windows)]
    #[test]
    fn canonical_default_directory_reads_existing_keyring_credential() {
        let fixture = crate::temp::TestDir::new("keyring-default-directory");
        let default = fixture.path();
        let daemon_root = default.canonicalize().unwrap();
        assert_ne!(daemon_root, default);

        let (cli_store, mock) = mock_backend();
        let credential = envelope("https://example.test", "existing-test-secret");
        cli_store.put_credential("existing", &credential).unwrap();

        let daemon_store = KeyringCredentialStore::with_store_and_service(
            mock,
            service_name_for_config_dir(&daemon_root, Some(default)),
        );
        assert_eq!(daemon_store.get_credential("existing"), Ok(credential));
    }

    /// A9.1a: two namespaces over ONE physical
    /// mock store are fully isolated — the native
    /// credential store is global, so the
    /// namespace is the isolation boundary, and
    /// this is the proof it holds.
    #[test]
    fn namespaces_isolate_credentials_in_one_store() {
        use std::path::Path;
        let mock: Arc<keyring_core::CredentialStore> =
            keyring_core::mock::Store::new().unwrap();
        let default = Path::new("/home/tester/.config/gev");
        let stable = KeyringCredentialStore::with_store_and_service(
            mock.clone(),
            service_name_for_config_dir(default, Some(default)),
        );
        let dev = KeyringCredentialStore::with_store_and_service(
            mock,
            service_name_for_config_dir(
                Path::new("/home/tester/.config/gev-dev"),
                Some(default),
            ),
        );
        let env = envelope("https://example.test", "dev-secret");
        dev.put_credential("cred-1", &env).unwrap();
        // The dev credential is absent from the
        // stable namespace, and vice versa.
        assert_eq!(
            stable.resolve_credential("cred-1"),
            Err(StoreError::Absent)
        );
        assert_eq!(dev.resolve_credential("cred-1").unwrap(), "dev-secret");
        stable
            .put_credential("cred-1", &envelope("https://example.test", "stable-secret"))
            .unwrap();
        assert_eq!(dev.resolve_credential("cred-1").unwrap(), "dev-secret");
        assert_eq!(
            stable.resolve_credential("cred-1").unwrap(),
            "stable-secret"
        );
    }
}

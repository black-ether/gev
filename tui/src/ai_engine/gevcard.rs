//! gevcard file backend (A6e-E1): the restricted
//! plaintext credential store, `gevcard.toml`,
//! implementing the engine's `CredentialStore`
//! contract ([`super::client`]).
//!
//! **E1 scope, stated plainly:** this backend is
//! NOT installed in any host and NOT consulted
//! by the resolver — `resolve_key_outcome` still
//! resolves `stored` providers against no store,
//! so they refuse as store-unavailable exactly
//! as in A6d. E1 delivers the contract, the
//! shared contract suite, and this backend for
//! review; policy resolution is E3 and live
//! resolver wiring is E4.
//!
//! ## Step 0 — what the A6c mechanism does and
//! does not defend against (verified from
//! `super::persist`'s code, not assumed)
//!
//! The backend's writes ride `persist::transact`
//! with the Unix mode hook set to `0o600`:
//!
//! - **Temp files** are created in the target's
//!   directory with `create_new` (an existing
//!   file or symlink at the temp path is never
//!   followed — creation fails instead), named
//!   `.<name>.tmp-<pid>-<counter>`, given the
//!   restricted mode at creation on Unix, synced,
//!   then renamed over the target. A failed
//!   attempt removes its temp; an orphaned temp
//!   (writer killed mid-write) is swept by the
//!   next transaction under the lock.
//! - **The landed write never follows a target
//!   symlink**: `rename` replaces the directory
//!   entry itself, so a symlinked target is
//!   replaced by the new regular file, not
//!   written through.
//! - **But the mechanism's read paths follow
//!   symlinks**: the fresh read inside the
//!   transaction (`fs::read`) and the sidecar
//!   lock open both follow a pre-planted link,
//!   and parent-directory components are
//!   followed throughout (`create_dir_all`, the
//!   temp's directory join). A symlinked target
//!   would be *read through* before being
//!   replaced, and a symlinked lock file would
//!   make the lock apply to the link's target.
//! - **This backend closes the target/lock gap
//!   itself**: before any get, put or delete, a
//!   target (and, for writes, the sidecar lock
//!   path) that exists as a symlink is refused
//!   as a store-integrity failure. The check is
//!   not atomic with the transaction — a
//!   same-user process able to swap paths inside
//!   the user's own config directory could race
//!   it, but such a process can already read the
//!   plaintext store, so the residual is outside
//!   this backend's threat model and is recorded
//!   here rather than papered over.
//! - **Parent components are followed by
//!   design**: a config directory that is itself
//!   a symlink (a common dotfiles arrangement)
//!   works, and its protection is the parent's
//!   own ownership and permissions.
//!
//! ## Permissions and Windows ACLs
//!
//! On Unix every landed write is mode `0o600`
//! from the temp's creation — there is no
//! window where the credential file exists at
//! its path with looser permissions, and a
//! pre-existing looser file is tightened by its
//! next write (the mode hook applies to the
//! replacement temp before the rename). The
//! sidecar `.lock` file carries no secrets and
//! keeps default permissions.
//!
//! On Windows the std library exposes no ACL
//! inspection or modification API, and the
//! mechanism's mode hook is Unix-only, so a
//! landed file carries the config directory's
//! inherited ACL (on a stock profile: the user,
//! SYSTEM and administrators). **E1 does not
//! claim Windows ACL enforcement or
//! verification.** Doing either requires the
//! `windows-sys` crate (Win32 security APIs —
//! `GetNamedSecurityInfoW` /
//! `SetNamedSecurityInfoW` and the current-user
//! SID) — a minimal platform dependency whose
//! requirement is reported here and in the E1
//! completion report for Jojo's decision; per
//! his instruction it is NOT added in E1.
//!
//! ## Outcomes and deletion
//!
//! A put is not reported successful until the
//! committed entry reads back equal **inside a
//! second locked transaction** — the
//! verification read happens under the same
//! sidecar lock the writers use, so it cannot
//! pass against bytes a concurrent writer is
//! mid-replacing, and it judges only this
//! store's own entry, so a concurrent writer's
//! disjoint entries cannot produce a false
//! verdict either way. A commit whose
//! verification or durability could not be
//! confirmed returns
//! [`StoreWriteOutcome::CommittedUnconfirmed`]
//! — distinct from a failed write (an `Err`,
//! nothing committed) and from a clean success.
//!
//! Deletion is **logical** deletion: the entry
//! is removed from the store file's records.
//! Nothing here claims — and no caller may
//! claim on this backend's behalf — physical
//! secure erasure of the underlying media:
//! freed blocks, filesystem journals, backups
//! and SSD wear-levelling are outside any
//! file-level store's control.
//!
//! The file's shape: a `#` header stating the
//! file contains secrets, then one
//! `[[credentials]]` entry per identifier,
//! sorted by identifier, each carrying the
//! bound origin beside the secret. An existing
//! file that does not parse, contains a
//! duplicate identifier, or holds an invalid
//! entry is a store-integrity failure for every
//! operation — never silently treated as empty
//! and never overwritten by a put or delete.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::client::{
    CredentialEnvelope, CredentialError, CredentialStore, StoreDeleteOutcome, StoreError,
    StoreWriteOutcome,
};
use super::persist::{self, PersistError, TransactOpts, TransactOutcome};

/// The contention deadline for credential
/// writes: the strict posture (management-class
/// operations, D-A6c-2).
fn store_opts() -> TransactOpts {
    let opts = TransactOpts::new(std::time::Duration::from_secs(2));
    #[cfg(unix)]
    let opts = opts.with_mode(0o600);
    opts
}

/// The on-disk shape (private: the file format
/// is this backend's own business; the contract
/// speaks envelopes, not TOML).
#[derive(Serialize, Deserialize, Default)]
struct StoreFile {
    #[serde(default)]
    credentials: Vec<StoredEntry>,
}

#[derive(Serialize, Deserialize)]
struct StoredEntry {
    id: String,
    origin: String,
    secret: String,
}

const FILE_HEADER: &str = "\
# gevcard credential store — this file contains API keys in plaintext.
# Do not share it, commit it to a repository, or sync it to other machines.
# Protection on Unix is the file mode (0600); gev never displays these values.
";

/// Parse store text into the entry map. `None`
/// (absent file) and empty/header-only text are
/// the empty store; anything malformed —
/// unparseable TOML, a duplicate identifier, an
/// entry failing envelope validation — is a
/// store-integrity failure.
fn parse_store(
    text: Option<&str>,
) -> Result<BTreeMap<String, CredentialEnvelope>, CredentialError> {
    let mut map = BTreeMap::new();
    let Some(text) = text else {
        return Ok(map);
    };
    if text.trim().is_empty() {
        return Ok(map);
    }
    let file: StoreFile = toml::from_str(text).map_err(|_| CredentialError::Integrity)?;
    for entry in file.credentials {
        validate_id(&entry.id)?;
        let envelope = CredentialEnvelope::new(entry.origin, entry.secret)?;
        if map.insert(entry.id, envelope).is_some() {
            return Err(CredentialError::Integrity);
        }
    }
    Ok(map)
}

/// Render the entry map to the canonical file
/// bytes (header + entries sorted by identifier
/// — the map's own order).
fn render_store(map: &BTreeMap<String, CredentialEnvelope>) -> String {
    let file = StoreFile {
        credentials: map
            .iter()
            .map(|(id, envelope)| StoredEntry {
                id: id.clone(),
                origin: envelope.origin().to_string(),
                secret: envelope.secret().as_str().to_string(),
            })
            .collect(),
    };
    let mut out = String::from(FILE_HEADER);
    // Serializing plain strings into TOML cannot
    // fail in practice; if it ever did, an empty
    // body under the header would still parse as
    // the map's entries were — it cannot, so the
    // expect states the invariant, not a hope.
    out.push_str(&toml::to_string(&file).expect("store entries serialize to TOML"));
    out
}

/// A credential identifier must be a usable
/// stable key (D7): non-empty, no surrounding
/// whitespace, no control characters.
fn validate_id(id: &str) -> Result<(), CredentialError> {
    if id.is_empty() || id.trim() != id || id.chars().any(|c| c.is_control()) {
        return Err(CredentialError::Integrity);
    }
    Ok(())
}

fn map_io(e: &std::io::Error) -> CredentialError {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        CredentialError::Denied
    } else {
        CredentialError::Unavailable
    }
}

/// Map a persistence failure from a write
/// transaction to the store's error surface.
/// `PostCommitDurability` never reaches here —
/// callers handle it as the committed-but-
/// unconfirmed outcome before mapping.
fn map_persist(e: PersistError<CredentialError>) -> CredentialError {
    match e {
        PersistError::LockUnavailable(io)
        | PersistError::ReadFailed(io)
        | PersistError::PreCommit(io) => map_io(&io),
        PersistError::LockContended => CredentialError::Unavailable,
        PersistError::MalformedContent => CredentialError::Integrity,
        PersistError::Aborted(e) => e,
        PersistError::PostCommitDurability(_) => CredentialError::Unavailable,
    }
}

/// How a write transaction committed, for the
/// outcome mapping at the store boundary.
enum Commit {
    /// Committed with the full fsync discipline.
    Clean,
    /// Committed, but the post-commit durability
    /// step could not be confirmed.
    DurabilityUnconfirmed,
    /// Nothing was written (the transform
    /// declined).
    Unchanged,
}

/// The gevcard file backend: one
/// `gevcard.toml` at an explicit path. Construct
/// with [`FileCredentialStore::new`] (tests,
/// future hosts that resolve the path
/// themselves) or
/// [`FileCredentialStore::default_location`]
/// (the consolidated `paths` chain).
pub struct FileCredentialStore {
    path: PathBuf,
    /// Test-only fault injection: pretend the
    /// verification read disagrees, to pin the
    /// committed-but-unconfirmed outcome.
    #[cfg(test)]
    inject_verification_failure: bool,
}

impl FileCredentialStore {
    /// A store at an explicit path.
    pub fn new(path: PathBuf) -> FileCredentialStore {
        FileCredentialStore {
            path,
            #[cfg(test)]
            inject_verification_failure: false,
        }
    }

    /// A store at the default location:
    /// `gevcard.toml` resolved through the
    /// consolidated configuration-path chain
    /// (`super::paths::gevcard_path_with` over
    /// the process environment). `None` when no
    /// home directory resolves.
    pub fn default_location() -> Option<FileCredentialStore> {
        super::paths::gevcard_path_with(&|name| std::env::var_os(name))
            .map(FileCredentialStore::new)
    }

    /// The store file's path.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Refuse a symlinked store path (see the
    /// module docs' Step 0 statement): the
    /// mechanism's reads follow links, so this
    /// backend does not operate through one. A
    /// missing path is fine — the store may not
    /// exist yet.
    fn refuse_target_symlink(&self) -> Result<(), CredentialError> {
        refuse_symlink(&self.path)
    }

    /// As `refuse_target_symlink`, plus the
    /// sidecar lock path — for writes, where the
    /// lock's identity is load-bearing.
    fn refuse_write_symlinks(&self) -> Result<(), CredentialError> {
        self.refuse_target_symlink()?;
        let mut lock_name = self.path.as_os_str().to_owned();
        lock_name.push(".lock");
        refuse_symlink(&PathBuf::from(lock_name))
    }

    /// Read and parse the current map from disk
    /// (the get path: atomic replacement means a
    /// plain read sees the old file or the new
    /// one, never a torn mixture).
    fn read_map(&self) -> Result<BTreeMap<String, CredentialEnvelope>, CredentialError> {
        self.refuse_target_symlink()?;
        match std::fs::read(&self.path) {
            Ok(bytes) => {
                let text = String::from_utf8(bytes).map_err(|_| CredentialError::Integrity)?;
                parse_store(Some(&text))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(map_io(&e)),
        }
    }

    /// Run one update transaction: parse the
    /// fresh map inside the lock, let `f` mutate
    /// it (returning `Some` to commit the
    /// mutation or `None` to decline), and
    /// report how the transaction committed.
    fn update<R>(
        &self,
        f: impl FnOnce(&mut BTreeMap<String, CredentialEnvelope>) -> Result<Option<R>, CredentialError>,
    ) -> Result<(Option<R>, Commit), CredentialError> {
        let mut slot: Option<R> = None;
        let result = persist::transact(&self.path, &store_opts(), |current| {
            let mut map = parse_store(current)?;
            match f(&mut map)? {
                Some(value) => {
                    slot = Some(value);
                    Ok(Some(render_store(&map)))
                }
                None => Ok(None),
            }
        });
        match result {
            Ok(TransactOutcome::Written) => Ok((slot, Commit::Clean)),
            Ok(TransactOutcome::Unchanged) => Ok((None, Commit::Unchanged)),
            Err(PersistError::PostCommitDurability(_)) => Ok((slot, Commit::DurabilityUnconfirmed)),
            Err(e) => Err(map_persist(e)),
        }
    }

    /// Verify, inside a locked no-change
    /// transaction, that the entry under `id`
    /// currently equals `expected` (`None`:
    /// that it is absent). See the module docs
    /// for why the verification rides the lock.
    fn verify(
        &self,
        id: &str,
        expected: Option<&CredentialEnvelope>,
    ) -> Result<(), CredentialError> {
        #[cfg(test)]
        if self.inject_verification_failure {
            return Err(CredentialError::Integrity);
        }
        self.refuse_target_symlink()?;
        let result = persist::transact(&self.path, &store_opts(), |current| {
            let map = parse_store(current)?;
            if map.get(id) == expected {
                Ok(None)
            } else {
                Err(CredentialError::Integrity)
            }
        });
        match result {
            Ok(_) => Ok(()),
            Err(e) => Err(map_persist(e)),
        }
    }
}

fn refuse_symlink(path: &std::path::Path) -> Result<(), CredentialError> {
    match std::fs::symlink_metadata(path) {
        Ok(md) if md.file_type().is_symlink() => Err(CredentialError::Integrity),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(map_io(&e)),
    }
}

impl CredentialStore for FileCredentialStore {
    fn resolve_credential(&self, credential: &str) -> Result<String, StoreError> {
        // The A6d resolver-facing shape. The
        // store boundary's integrity class has no
        // counterpart in the A6d taxonomy; until
        // E4 extends the resolution outcomes, it
        // surfaces here as Unavailable — the
        // store's own surface (get/put/delete)
        // keeps the distinction, and no code path
        // in E1 installs this backend in the
        // resolver at all.
        match self.get_credential(credential) {
            Ok(envelope) => Ok(envelope.secret().as_str().to_string()),
            Err(CredentialError::Absent) => Err(StoreError::Absent),
            Err(CredentialError::Denied) => Err(StoreError::Denied),
            Err(CredentialError::Cancelled) => Err(StoreError::Cancelled),
            Err(CredentialError::Unavailable | CredentialError::Integrity) => {
                Err(StoreError::Unavailable)
            }
        }
    }

    fn get_credential(&self, credential: &str) -> Result<CredentialEnvelope, CredentialError> {
        validate_id(credential)?;
        let map = self.read_map()?;
        map.get(credential).cloned().ok_or(CredentialError::Absent)
    }

    fn put_credential(
        &self,
        credential: &str,
        envelope: &CredentialEnvelope,
    ) -> Result<StoreWriteOutcome, CredentialError> {
        validate_id(credential)?;
        self.refuse_write_symlinks()?;
        let envelope = envelope.clone();
        let (_, commit) = self.update(|map| {
            map.insert(credential.to_string(), envelope.clone());
            Ok(Some(()))
        })?;
        match commit {
            Commit::DurabilityUnconfirmed => Ok(StoreWriteOutcome::CommittedUnconfirmed),
            Commit::Unchanged => Ok(StoreWriteOutcome::CommittedUnconfirmed),
            Commit::Clean => match self.verify(credential, Some(&envelope)) {
                Ok(()) => Ok(StoreWriteOutcome::Committed),
                Err(_) => Ok(StoreWriteOutcome::CommittedUnconfirmed),
            },
        }
    }

    fn delete_credential(&self, credential: &str) -> Result<StoreDeleteOutcome, CredentialError> {
        validate_id(credential)?;
        self.refuse_write_symlinks()?;
        let (_, commit) = self.update(|map| Ok(map.remove(credential).map(|_| ())))?;
        match commit {
            Commit::Unchanged => Ok(StoreDeleteOutcome::AlreadyAbsent),
            Commit::DurabilityUnconfirmed => Ok(StoreDeleteOutcome::DeletedUnconfirmed),
            Commit::Clean => match self.verify(credential, None) {
                Ok(()) => Ok(StoreDeleteOutcome::Deleted),
                Err(_) => Ok(StoreDeleteOutcome::DeletedUnconfirmed),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::client::StoreError as _StoreError;
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    // ---------- shared helpers ----------

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> TestDir {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "gev-gevcard-test-{}-{}-{}",
                std::process::id(),
                tag,
                n
            ));
            std::fs::create_dir_all(&dir).unwrap();
            TestDir(dir)
        }

        fn store(&self) -> FileCredentialStore {
            FileCredentialStore::new(self.0.join("gevcard.toml"))
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn envelope(origin: &str, secret: &str) -> CredentialEnvelope {
        CredentialEnvelope::new(origin, secret).unwrap()
    }

    // ---------- the shared contract suite ----------
    //
    // One backend-independent harness: every
    // backend runs it unchanged (the file
    // backend below, the keyring backend in E2
    // against the crate's mock). It assumes only
    // the `CredentialStore` contract — no file,
    // no path, no TOML.

    /// An in-memory backend, proving the suite
    /// carries no file-backend assumptions.
    #[derive(Default)]
    struct MemoryStore {
        map: Mutex<BTreeMap<String, CredentialEnvelope>>,
    }

    impl CredentialStore for MemoryStore {
        fn resolve_credential(&self, credential: &str) -> Result<String, _StoreError> {
            match self.get_credential(credential) {
                Ok(e) => Ok(e.secret().as_str().to_string()),
                Err(CredentialError::Absent) => Err(_StoreError::Absent),
                Err(_) => Err(_StoreError::Unavailable),
            }
        }

        fn get_credential(&self, credential: &str) -> Result<CredentialEnvelope, CredentialError> {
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
            self.map
                .lock()
                .unwrap()
                .insert(credential.to_string(), envelope.clone());
            Ok(StoreWriteOutcome::Committed)
        }

        fn delete_credential(
            &self,
            credential: &str,
        ) -> Result<StoreDeleteOutcome, CredentialError> {
            match self.map.lock().unwrap().remove(credential) {
                Some(_) => Ok(StoreDeleteOutcome::Deleted),
                None => Ok(StoreDeleteOutcome::AlreadyAbsent),
            }
        }
    }

    fn run_contract_suite<S: CredentialStore>(store: &S) {
        let first = envelope("https://api.example/v1", "fixture-secret-one");
        let second = envelope("https://other.example/v2", "fixture-secret-two");

        // Get of a never-stored ID is Absent —
        // distinct from every failure class.
        assert_eq!(
            store.get_credential("contract-main"),
            Err(CredentialError::Absent)
        );
        // Put/get round-trip, envelope intact:
        // the bound origin survives byte-exact.
        assert_eq!(
            store.put_credential("contract-main", &first),
            Ok(StoreWriteOutcome::Committed)
        );
        assert_eq!(store.get_credential("contract-main"), Ok(first));
        // Overwrite replaces, wholly.
        assert_eq!(
            store.put_credential("contract-main", &second),
            Ok(StoreWriteOutcome::Committed)
        );
        assert_eq!(store.get_credential("contract-main"), Ok(second.clone()));
        // The resolver-facing read agrees.
        assert_eq!(
            store.resolve_credential("contract-main"),
            Ok("fixture-secret-two".to_string())
        );
        // Delete removes; the entry is gone.
        assert_eq!(
            store.delete_credential("contract-main"),
            Ok(StoreDeleteOutcome::Deleted)
        );
        assert_eq!(
            store.get_credential("contract-main"),
            Err(CredentialError::Absent)
        );
        // Delete of an absent ID: the defined
        // outcome, not an error.
        assert_eq!(
            store.delete_credential("contract-main"),
            Ok(StoreDeleteOutcome::AlreadyAbsent)
        );
        let _ = second;
    }

    #[test]
    fn contract_suite_memory_store() {
        run_contract_suite(&MemoryStore::default());
    }

    #[test]
    fn contract_suite_file_backend() {
        let dir = TestDir::new("contract-file");
        run_contract_suite(&dir.store());
    }

    /// The write-verification property, fault-
    /// injected: a backend whose read-back
    /// disagrees must not report the write as
    /// successful. The double's put performs the
    /// same store-then-verify shape the real
    /// backends use, with its get rigged to
    /// answer a different secret after the put.
    struct ReadBackFaultStore {
        inner: MemoryStore,
        rigged: AtomicBool,
    }

    impl CredentialStore for ReadBackFaultStore {
        fn resolve_credential(&self, credential: &str) -> Result<String, _StoreError> {
            self.inner.resolve_credential(credential)
        }

        fn get_credential(&self, credential: &str) -> Result<CredentialEnvelope, CredentialError> {
            let found = self.inner.get_credential(credential)?;
            if self.rigged.load(Ordering::Relaxed) {
                return Ok(envelope(found.origin(), "fixture-secret-rigged"));
            }
            Ok(found)
        }

        fn put_credential(
            &self,
            credential: &str,
            env: &CredentialEnvelope,
        ) -> Result<StoreWriteOutcome, CredentialError> {
            self.inner.put_credential(credential, env)?;
            self.rigged.store(true, Ordering::Relaxed);
            // The verification read-back: it
            // disagrees, so the write fails
            // rather than reporting success.
            if self.get_credential(credential)? != *env {
                return Err(CredentialError::Integrity);
            }
            Ok(StoreWriteOutcome::Committed)
        }

        fn delete_credential(
            &self,
            credential: &str,
        ) -> Result<StoreDeleteOutcome, CredentialError> {
            self.inner.delete_credential(credential)
        }
    }

    #[test]
    fn contract_write_verification_fault_injected() {
        let store = ReadBackFaultStore {
            inner: MemoryStore::default(),
            rigged: AtomicBool::new(false),
        };
        let env = envelope("https://api.example/v1", "fixture-secret-one");
        assert_eq!(
            store.put_credential("fault-main", &env),
            Err(CredentialError::Integrity),
            "a store whose read-back disagrees fails the write"
        );
    }

    #[test]
    fn failure_classes_are_distinct_and_map_from_store_error() {
        let classes = [
            CredentialError::Absent,
            CredentialError::Unavailable,
            CredentialError::Denied,
            CredentialError::Cancelled,
            CredentialError::Integrity,
        ];
        for (i, a) in classes.iter().enumerate() {
            for b in &classes[i + 1..] {
                assert_ne!(a, b);
            }
        }
        assert_eq!(
            CredentialError::from(_StoreError::Absent),
            CredentialError::Absent
        );
        assert_eq!(
            CredentialError::from(_StoreError::Unavailable),
            CredentialError::Unavailable
        );
        assert_eq!(
            CredentialError::from(_StoreError::Denied),
            CredentialError::Denied
        );
        assert_eq!(
            CredentialError::from(_StoreError::Cancelled),
            CredentialError::Cancelled
        );
    }

    // ---------- redaction ----------

    #[test]
    fn secret_bearing_types_never_format_the_secret() {
        let env = envelope("https://api.example/v1", "fixture-secret-visible");
        let debug = format!("{env:?}");
        assert!(
            debug.contains("https://api.example/v1"),
            "origin is not a secret: {debug}"
        );
        assert!(
            !debug.contains("fixture-secret-visible"),
            "the secret must not appear in Debug output: {debug}"
        );
        assert_eq!(
            format!("{:?}", env.secret()),
            "CredentialSecret([redacted])"
        );
        // Error surfaces carry no payload: every
        // class's Display/Debug is free of any
        // secret-shaped material by construction
        // (no variant holds a string).
        for e in [
            CredentialError::Absent,
            CredentialError::Unavailable,
            CredentialError::Denied,
            CredentialError::Cancelled,
            CredentialError::Integrity,
        ] {
            assert!(!format!("{e} {e:?}").contains("fixture-secret"));
        }
    }

    #[test]
    fn malformed_store_is_integrity_and_never_overwritten() {
        let dir = TestDir::new("malformed");
        let store = dir.store();
        // A broken file that happens to contain
        // secret-shaped text: the error must
        // name the class only, never echo it.
        let broken = "credentials = [ { id = \"fixture-secret-in-file\"\n";
        std::fs::write(&store.path, broken).unwrap();
        let err = store.get_credential("anything").unwrap_err();
        assert_eq!(err, CredentialError::Integrity);
        assert!(!format!("{err} {err:?}").contains("fixture-secret-in-file"));
        // A put refuses too, and the broken file
        // is left byte-identical (never folded
        // into "empty store, overwrite away").
        assert_eq!(
            store.put_credential(
                "new-id",
                &envelope("https://a.example", "fixture-secret-new")
            ),
            Err(CredentialError::Integrity)
        );
        assert_eq!(std::fs::read_to_string(&store.path).unwrap(), broken);
    }

    // ---------- file backend specifics ----------

    #[cfg(unix)]
    #[test]
    fn file_backend_lands_owner_only_and_tightens_on_write() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TestDir::new("mode");
        let store = dir.store();
        store
            .put_credential(
                "mode-main",
                &envelope("https://a.example", "fixture-secret-mode"),
            )
            .unwrap();
        let mode = std::fs::metadata(&store.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the landed store is owner-only");
        // A pre-existing looser file is
        // tightened by its next write (the mode
        // hook applies to the replacement temp).
        std::fs::set_permissions(&store.path, std::fs::Permissions::from_mode(0o644)).unwrap();
        store
            .put_credential(
                "mode-two",
                &envelope("https://b.example", "fixture-secret-mode2"),
            )
            .unwrap();
        let mode = std::fs::metadata(&store.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn file_backend_refuses_symlinked_target_and_lock() {
        let dir = TestDir::new("symlink");
        let store = dir.store();
        let elsewhere = dir.0.join("elsewhere.toml");
        std::fs::write(
            &elsewhere,
            "[[credentials]]\nid = \"linked\"\norigin = \"https://a.example\"\nsecret = \"fixture-secret-linked\"\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(&elsewhere, &store.path).unwrap();
        assert_eq!(
            store.get_credential("linked"),
            Err(CredentialError::Integrity),
            "a symlinked store file is refused, not read through"
        );
        assert_eq!(
            store.put_credential("new", &envelope("https://a.example", "fixture-secret-new")),
            Err(CredentialError::Integrity)
        );
        assert!(
            std::fs::symlink_metadata(&store.path)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link itself is left in place, untouched"
        );

        // The sidecar lock as a symlink is
        // refused for writes (its identity is
        // what the lock discipline rests on).
        let dir2 = TestDir::new("symlink-lock");
        let store2 = dir2.store();
        let lock_target = dir2.0.join("lock-target");
        std::fs::write(&lock_target, "").unwrap();
        let mut lock_name = store2.path.as_os_str().to_owned();
        lock_name.push(".lock");
        std::os::unix::fs::symlink(&lock_target, PathBuf::from(lock_name)).unwrap();
        assert_eq!(
            store2.put_credential("new", &envelope("https://a.example", "fixture-secret-new")),
            Err(CredentialError::Integrity)
        );
    }

    #[test]
    fn file_backend_committed_but_unconfirmed_when_verification_fails() {
        let dir = TestDir::new("unconfirmed");
        let mut store = dir.store();
        store.inject_verification_failure = true;
        let env = envelope("https://a.example", "fixture-secret-unconfirmed");
        assert_eq!(
            store.put_credential("unconfirmed-main", &env),
            Ok(StoreWriteOutcome::CommittedUnconfirmed),
            "a commit whose verification cannot be confirmed is its own outcome"
        );
        // And it is truthful: the value DID
        // commit — a healthy store reads it back.
        let healthy = dir.store();
        assert_eq!(healthy.get_credential("unconfirmed-main"), Ok(env));
    }

    #[test]
    fn file_backend_interrupted_write_residue_is_swept() {
        // A killed writer's orphaned temp (named
        // exactly as the mechanism names temps)
        // does not wedge the store: the next
        // transaction sweeps it, and the store
        // holds old-or-new, never the orphan's
        // garbage.
        let dir = TestDir::new("residue");
        let store = dir.store();
        store
            .put_credential(
                "first",
                &envelope("https://a.example", "fixture-secret-first"),
            )
            .unwrap();
        let orphan = dir
            .0
            .join(format!(".gevcard.toml.tmp-{}-999", std::process::id()));
        std::fs::write(&orphan, "torn garbage").unwrap();
        store
            .put_credential(
                "second",
                &envelope("https://b.example", "fixture-secret-second"),
            )
            .unwrap();
        assert!(!orphan.exists(), "the orphan temp was swept");
        assert_eq!(
            store.get_credential("first").unwrap().secret().as_str(),
            "fixture-secret-first"
        );
        assert_eq!(
            store.get_credential("second").unwrap().secret().as_str(),
            "fixture-secret-second"
        );
    }

    #[test]
    fn default_path_resolves_through_the_shared_chain() {
        let vars: std::collections::HashMap<&str, std::ffi::OsString> =
            [("HOME", std::ffi::OsString::from("/home/tester"))]
                .into_iter()
                .collect();
        let path = super::super::paths::gevcard_path_with(&|name| vars.get(name).cloned()).unwrap();
        assert_eq!(
            path,
            PathBuf::from("/home/tester")
                .join(".config")
                .join("gev")
                .join("gevcard.toml")
        );
    }

    // ---------- concurrency (store level) ----------

    const CHILD_ENV: &str = "GEV_GEVCARD_CHILD";
    const CHILD_DIR_ENV: &str = "GEV_GEVCARD_CHILD_DIR";
    const TEST_PREFIX: &str = "ai_engine::gevcard::tests::";

    fn child_spec(test: &str) -> Option<(String, PathBuf)> {
        let spec = std::env::var(CHILD_ENV).ok()?;
        let (name, role) = spec.split_once(':')?;
        if name != test {
            return None;
        }
        let dir = PathBuf::from(std::env::var(CHILD_DIR_ENV).ok()?);
        Some((role.to_string(), dir))
    }

    fn spawn_child(test: &str, role: &str, dir: &std::path::Path) -> std::process::Child {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{TEST_PREFIX}{test}"),
                "--test-threads=1",
            ])
            .env(CHILD_ENV, format!("{test}:{role}"))
            .env(CHILD_DIR_ENV, dir)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn wait_child(mut child: std::process::Child, what: &str) -> std::process::Output {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            match child.try_wait().unwrap() {
                Some(_) => return child.wait_with_output().unwrap(),
                None => {
                    assert!(Instant::now() < deadline, "child ({what}) did not finish");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    fn wait_for_file(path: &std::path::Path, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !path.exists() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Two processes storing disjoint
    /// credentials through the mechanism: every
    /// entry survives (no lost update), and each
    /// put along the way reported a verified
    /// commit — the verification read rides the
    /// same lock, so the other process's writes
    /// cannot produce a false verdict.
    #[test]
    fn two_processes_store_disjoint_credentials() {
        const TEST: &str = "two_processes_store_disjoint_credentials";
        if let Some((role, dir)) = child_spec(TEST) {
            let store = FileCredentialStore::new(dir.join("gevcard.toml"));
            wait_for_file(&dir.join("go"), "the start gate");
            for i in 1..=8 {
                let env = envelope("https://a.example", &format!("fixture-secret-{role}-{i}"));
                match store.put_credential(&format!("cred-{role}"), &env) {
                    Ok(StoreWriteOutcome::Committed) => {}
                    other => {
                        eprintln!("child {role} put {i} gave {other:?}");
                        std::process::exit(3);
                    }
                }
            }
            std::process::exit(0);
        }
        let dir = TestDir::new("processes");
        let a = spawn_child(TEST, "a", &dir.0);
        let b = spawn_child(TEST, "b", &dir.0);
        std::fs::write(dir.0.join("go"), "").unwrap();
        for (child, what) in [(a, "writer a"), (b, "writer b")] {
            let output = wait_child(child, what);
            assert!(
                output.status.success(),
                "child ({what}) failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let store = dir.store();
        assert_eq!(
            store.get_credential("cred-a").unwrap().secret().as_str(),
            "fixture-secret-a-8"
        );
        assert_eq!(
            store.get_credential("cred-b").unwrap().secret().as_str(),
            "fixture-secret-b-8"
        );
    }

    /// Verification under concurrent disjoint
    /// writes (threads, separate store handles
    /// on the same path): every put of this
    /// test's own entry verifies Committed —
    /// the locked verification judges only its
    /// own entry, so the concurrent writer's
    /// churn on other entries cannot produce a
    /// false pass or a false failure.
    #[test]
    fn verification_holds_under_concurrent_disjoint_writes() {
        let dir = TestDir::new("verify-concurrent");
        let path = dir.0.join("gevcard.toml");
        let churn_path = path.clone();
        let churn = std::thread::spawn(move || {
            let store = FileCredentialStore::new(churn_path);
            for i in 1..=10 {
                let env = envelope("https://c.example", &format!("fixture-secret-churn-{i}"));
                store.put_credential("churn", &env).unwrap();
            }
        });
        let store = FileCredentialStore::new(path);
        for i in 1..=10 {
            let env = envelope("https://a.example", &format!("fixture-secret-mine-{i}"));
            assert_eq!(
                store.put_credential("mine", &env),
                Ok(StoreWriteOutcome::Committed),
                "put {i} verifies against its own entry only"
            );
        }
        churn.join().unwrap();
        assert_eq!(
            store.get_credential("mine").unwrap().secret().as_str(),
            "fixture-secret-mine-10"
        );
        assert_eq!(
            store.get_credential("churn").unwrap().secret().as_str(),
            "fixture-secret-churn-10"
        );
    }
}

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
//! **E3 adds** the storage-policy layer in
//! [`policy`]: the `[gevcard]` table's
//! parse/resolve/persist API and the first-time
//! setup flow (verified store first, the
//! persisted policy pointer second, the provider
//! definition last), with the plaintext-consent
//! rule and the partial-success matrix as
//! characterized there. The resolver still
//! installs no live backend after E3.
//!
//! **E4 wires it live:** [`installed_store`]
//! (in [`policy`]) builds the backend the
//! persisted policy selects, hosts attach it to
//! the engine's session, and the live resolution
//! (`super::client::resolve_key_live`) reads
//! envelopes through this backend's
//! `get_credential` — origin binding, the HTTPS
//! rule and the distinct integrity outcome all
//! ride on that read.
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
//! its path with looser permissions. The
//! sidecar `.lock` file carries no secrets and
//! keeps default permissions.
//!
//! On Windows, the E1 follow-up adds the
//! enforcement E1 reported as a requirement:
//! the `windows-sys` dependency (approved by
//! Jojo; the version the tree already carried)
//! backs [`winacl`], which gives every
//! credential temp the intended protected DACL
//! at creation — owner the current user,
//! inheritance cut, access only for the user,
//! SYSTEM and Administrators — through the
//! mechanism's Windows temp-creation hook, so
//! no credential file ever exists under a
//! broader descriptor, and the rename lands
//! the store file with that DACL. After a
//! write commits, the landed file's DACL is
//! read back and compared; a mismatch downgrades
//! the outcome to the unconfirmed class.
//!
//! ## Read-path posture verification (E1
//! follow-up)
//!
//! Permissions are verified on **reads**, not
//! only on writes: every get, put and delete
//! first checks the environment the store
//! lives in.
//!
//! - **The directory** (the store path's
//!   parent, resolved through any symlinks —
//!   parent symlinks are followed by design,
//!   and the directory at the end of the
//!   resolution is what gets verified) must be
//!   owned by the current user and not writable
//!   by anyone else (Unix: no group/other write
//!   bits; Windows: no write-like ACE for a SID
//!   outside the intended three). A directory
//!   failure is refused as a store-integrity
//!   failure and never repaired — the directory
//!   is gev's shared config directory, not this
//!   backend's own file, so the backend does
//!   not chmod or re-ACL it.
//! - **The store file**, if it exists, must be
//!   owned by the current user (a foreign owner
//!   is refused, never repaired — the backend
//!   does not take over another user's file)
//!   and must carry the owner-only posture
//!   (Unix mode `0o600`; the Windows intended
//!   DACL). A posture deviation under the
//!   right owner is **repaired** — the mode is
//!   tightened / the DACL replaced — and then
//!   re-verified before the operation proceeds;
//!   a repair that does not hold is refused as
//!   a store-integrity failure. This is what
//!   makes a store file created by an older
//!   build (inherited ACL, looser mode) safe to
//!   keep using: the first operation against
//!   it tightens it, or refuses it.
//!
//! On Unix the owner comparison uses the
//! process's effective uid where the platform
//! exposes it to std (Linux: `/proc/self`) plus
//! a file/directory owner-consistency check
//! that works everywhere; the mode repair is
//! also the backstop — tightening a file the
//! process does not own fails, and the
//! re-verification then refuses it.
//!
//! ## Outcomes and deletion
//!
//! A put is not reported successful until the
//! committed entry reads back equal **inside
//! the same transaction** — the mechanism's
//! post-commit verification step
//! (`persist::transact_verified`) re-reads the
//! committed bytes while the sidecar lock is
//! still held and the backend's checker judges
//! only its own entry, so no intervening
//! modification — of the same entry or any
//! other — can slip between the commit and its
//! verification, and a concurrent writer's
//! disjoint entries cannot produce a false
//! verdict either way. (E1 originally verified
//! in a second locked transaction; the
//! follow-up's hook closed the same-entry gap
//! that design left.) A commit whose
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
use super::persist::{self, PersistError, TransactOpts, VerifiedOutcome};

#[cfg(windows)]
pub(crate) mod winacl;

mod keyring;

mod policy;

/// Fixture plumbing for integration tests (the
/// controlled directory descriptor), compiled
/// only in test builds — `cfg(test)`, or the
/// non-default `test-support` feature the
/// dev-dependency self-reference enables.
/// Never part of a default build.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod test_support;

pub use keyring::{
    exceeds_windows_blob_limit, service_name_for_config_dir, KeyringCredentialStore,
    KeyringPersistence, WINDOWS_CREDENTIAL_BLOB_LIMIT,
};
pub use policy::{
    installed_store, installed_store_with_backend, load_policy_from, parse_policy, persist_backend, setup_store_credential,
    setup_stored_provider, CredentialHalf, DefinitionFailure, DefinitionHalf, GevcardPolicy,
    KeyringCandidate, PlaintextConsent, PointerOutcome, PolicyError, PolicyWriteFailure,
    PolicyWriteRefusal, ProviderSetupOutcome, SetupOutcome, SetupRefusal, SetupReport,
    SetupStores, StorageBackend, StoragePolicy,
};

/// The contention deadline for credential
/// writes: the strict posture (management-class
/// operations, D-A6c-2). On Unix the mode hook
/// makes every temp owner-only from creation;
/// on Windows the temp-creation hook makes
/// every temp carry the intended protected
/// DACL from creation (see [`winacl`]).
fn store_opts() -> TransactOpts {
    let opts = TransactOpts::new(std::time::Duration::from_secs(2));
    #[cfg(unix)]
    let opts = opts.with_mode(0o600);
    #[cfg(windows)]
    let opts = opts.with_temp_create(winacl::create_protected_temp);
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
    /// Committed, durability confirmed, and the
    /// store's own entry verified in the same
    /// lock (see `update`).
    Clean,
    /// Committed, but the post-commit durability
    /// step or the in-lock verification could
    /// not be confirmed.
    Unconfirmed,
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
        self.verify_environment()?;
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
    /// `verify` judges the committed map — it
    /// runs on the bytes the transaction
    /// actually landed, re-read under the same
    /// lock before it is released (the
    /// mechanism's post-commit verification
    /// step), so the verdict cannot be produced
    /// by, or invalidated by, an intervening
    /// transaction. A negative verdict is the
    /// committed-but-unconfirmed class, never a
    /// failed write.
    fn update<R>(
        &self,
        f: impl FnOnce(&mut BTreeMap<String, CredentialEnvelope>) -> Result<Option<R>, CredentialError>,
        verify: impl Fn(&BTreeMap<String, CredentialEnvelope>) -> bool,
    ) -> Result<(Option<R>, Commit), CredentialError> {
        let mut slot: Option<R> = None;
        let result = persist::transact_verified(
            &self.path,
            &store_opts(),
            |current| {
                let mut map = parse_store(current)?;
                match f(&mut map)? {
                    Some(value) => {
                        slot = Some(value);
                        Ok(Some(render_store(&map)))
                    }
                    None => Ok(None),
                }
            },
            |committed| {
                #[cfg(test)]
                if self.inject_verification_failure {
                    return false;
                }
                match parse_store(Some(committed)) {
                    Ok(map) => verify(&map),
                    Err(_) => false,
                }
            },
        );
        match result {
            Ok(VerifiedOutcome::Verified) => Ok((slot, Commit::Clean)),
            Ok(VerifiedOutcome::Unconfirmed) => Ok((slot, Commit::Unconfirmed)),
            Ok(VerifiedOutcome::Unchanged) => Ok((None, Commit::Unchanged)),
            Err(PersistError::PostCommitDurability(_)) => Ok((slot, Commit::Unconfirmed)),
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

// ---------- environment posture (E1 follow-up) ----------
//
// The policy the module docs state: the store's
// directory is refused when wrong, never
// repaired; the store file is repaired when
// its owner is the current user and its
// permissions are merely loose, and refused
// when its owner is anyone else.

/// The posture verdict for one existing file
/// (the Unix side; Windows uses `winacl`'s own
/// verdict type).
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Posture {
    /// Owner and permissions are as intended.
    Sound,
    /// Right owner, loose permissions: tighten
    /// and re-verify.
    Repairable,
    /// Wrong owner: refuse, never repair.
    Refuse,
}

/// The process's effective uid, where std can
/// see it: std exposes no `geteuid`, but on
/// Linux the owner of `/proc/self` is the
/// process's effective uid. `None` elsewhere —
/// the file/directory owner-consistency check
/// is the anchor there.
#[cfg(unix)]
fn effective_uid() -> Option<u32> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt as _;
        std::fs::metadata("/proc/self").ok().map(|md| md.uid())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Judge a store file's metadata: owned by the
/// effective user (falling back to the
/// directory's owner as the expected owner)
/// and carrying no group/other permission bits.
#[cfg(unix)]
fn assess_file_posture(md: &std::fs::Metadata, dir_md: &std::fs::Metadata) -> Posture {
    use std::os::unix::fs::MetadataExt as _;
    use std::os::unix::fs::PermissionsExt as _;
    let expected_owner = effective_uid().unwrap_or_else(|| dir_md.uid());
    if md.uid() != expected_owner {
        return Posture::Refuse;
    }
    if md.permissions().mode() & 0o077 != 0 {
        Posture::Repairable
    } else {
        Posture::Sound
    }
}

/// Judge the store directory's metadata: owned
/// by the effective user where determinable,
/// and not writable by group or others.
#[cfg(unix)]
fn assess_dir_posture(md: &std::fs::Metadata) -> Result<(), CredentialError> {
    use std::os::unix::fs::MetadataExt as _;
    use std::os::unix::fs::PermissionsExt as _;
    if let Some(euid) = effective_uid() {
        if md.uid() != euid {
            return Err(CredentialError::Integrity);
        }
    }
    if md.permissions().mode() & 0o022 != 0 {
        return Err(CredentialError::Integrity);
    }
    Ok(())
}

#[cfg(unix)]
fn verify_directory_posture(dir: &std::path::Path) -> Result<(), CredentialError> {
    let md = std::fs::metadata(dir).map_err(|e| map_io(&e))?;
    assess_dir_posture(&md)
}

#[cfg(windows)]
fn verify_directory_posture(dir: &std::path::Path) -> Result<(), CredentialError> {
    match winacl::assess_directory(dir) {
        Ok(winacl::AclVerdict::Ok) => Ok(()),
        // Owned by someone else, or writable by
        // an outsider: refused, never repaired —
        // the directory is shared gev space.
        Ok(_) => Err(CredentialError::Integrity),
        Err(e) => Err(map_io(&e)),
    }
}

#[cfg(not(any(unix, windows)))]
fn verify_directory_posture(_dir: &std::path::Path) -> Result<(), CredentialError> {
    Ok(())
}

impl FileCredentialStore {
    /// Verify the environment every operation
    /// runs against (see the module docs' posture
    /// section): the resolved store directory,
    /// then the store file itself when it exists.
    /// Called on reads as well as writes.
    fn verify_environment(&self) -> Result<(), CredentialError> {
        let parent = match self.path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        // Parent-directory symlinks are followed
        // by design (the path chain may resolve
        // through them); the directory at the END
        // of the resolution is what gets verified.
        let resolved = std::fs::canonicalize(&parent).map_err(|e| map_io(&e))?;
        // The resolved object must actually BE
        // a directory before any directory
        // assessment judges it: a regular file
        // sitting where the store's directory
        // belongs is an unsupported object type,
        // classified Unavailable — assessing its
        // descriptor as a directory's would
        // misreport it as a posture (Integrity)
        // failure.
        let resolved_md = std::fs::metadata(&resolved).map_err(|e| map_io(&e))?;
        if !resolved_md.is_dir() {
            return Err(CredentialError::Unavailable);
        }
        verify_directory_posture(&resolved)?;
        match std::fs::metadata(&self.path) {
            Ok(_) => self.verify_file_posture(&resolved),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(map_io(&e)),
        }
    }

    #[cfg(unix)]
    fn verify_file_posture(&self, dir: &std::path::Path) -> Result<(), CredentialError> {
        use std::os::unix::fs::PermissionsExt as _;
        let dir_md = std::fs::metadata(dir).map_err(|e| map_io(&e))?;
        let md = std::fs::metadata(&self.path).map_err(|e| map_io(&e))?;
        match assess_file_posture(&md, &dir_md) {
            Posture::Sound => Ok(()),
            Posture::Refuse => Err(CredentialError::Integrity),
            Posture::Repairable => {
                // Tighten, then re-judge from a
                // fresh stat: only a file that now
                // reads back Sound is used. (A
                // foreign-owned file never reaches
                // here — that is Refuse — and on a
                // platform where the owner check
                // fell back to consistency, a chmod
                // the process has no right to make
                // fails and surfaces as the typed
                // denial instead.)
                let mut perms = md.permissions();
                perms.set_mode(0o600);
                std::fs::set_permissions(&self.path, perms).map_err(|e| map_io(&e))?;
                let md = std::fs::metadata(&self.path).map_err(|e| map_io(&e))?;
                match assess_file_posture(&md, &dir_md) {
                    Posture::Sound => Ok(()),
                    _ => Err(CredentialError::Integrity),
                }
            }
        }
    }

    #[cfg(windows)]
    fn verify_file_posture(&self, _dir: &std::path::Path) -> Result<(), CredentialError> {
        match winacl::assess_file(&self.path) {
            Ok(winacl::AclVerdict::Ok) => Ok(()),
            Ok(winacl::AclVerdict::Refuse) => Err(CredentialError::Integrity),
            Ok(winacl::AclVerdict::Repair) => {
                // Replace the DACL wholesale (the
                // file an older build landed with
                // an inherited ACL takes this path),
                // then re-judge: only Ok proceeds.
                winacl::repair_file(&self.path).map_err(|e| map_io(&e))?;
                match winacl::assess_file(&self.path) {
                    Ok(winacl::AclVerdict::Ok) => Ok(()),
                    _ => Err(CredentialError::Integrity),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(map_io(&e)),
        }
    }

    #[cfg(not(any(unix, windows)))]
    fn verify_file_posture(&self, _dir: &std::path::Path) -> Result<(), CredentialError> {
        Ok(())
    }

    /// On Windows, a clean commit is reported
    /// only once the landed file's DACL also
    /// reads back as the intended one. The temp
    /// is born with that DACL and the rename
    /// preserves it, so this should always hold;
    /// a mismatch downgrades the outcome to the
    /// unconfirmed class rather than failing a
    /// write that did commit. (On Unix the
    /// in-lock content verification plus the
    /// mode hook are the whole story.)
    fn landed_posture_confirmed(&self) -> bool {
        #[cfg(windows)]
        return winacl::verify_landed(&self.path);
        #[cfg(not(windows))]
        return true;
    }
}

impl CredentialStore for FileCredentialStore {
    fn resolve_credential(&self, credential: &str) -> Result<String, StoreError> {
        // The A6d resolver-facing shape. The E1
        // interim fold (integrity surfacing here
        // as Unavailable, because the A6d taxonomy
        // had no integrity class) is retired in
        // E4: `StoreError` carries the integrity
        // class now, so "the store is in a state I
        // refuse to trust" stays distinguishable
        // from "no credential is available" at
        // every resolver surface. (The live send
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
        self.verify_environment()?;
        let envelope = envelope.clone();
        let expected = envelope.clone();
        let (_, commit) = self.update(
            |map| {
                map.insert(credential.to_string(), envelope.clone());
                Ok(Some(()))
            },
            |map| map.get(credential) == Some(&expected),
        )?;
        match commit {
            Commit::Unconfirmed => Ok(StoreWriteOutcome::CommittedUnconfirmed),
            Commit::Unchanged => Ok(StoreWriteOutcome::CommittedUnconfirmed),
            Commit::Clean => {
                if self.landed_posture_confirmed() {
                    Ok(StoreWriteOutcome::Committed)
                } else {
                    Ok(StoreWriteOutcome::CommittedUnconfirmed)
                }
            }
        }
    }

    fn delete_credential(&self, credential: &str) -> Result<StoreDeleteOutcome, CredentialError> {
        validate_id(credential)?;
        self.refuse_write_symlinks()?;
        self.verify_environment()?;
        let (_, commit) = self.update(
            |map| Ok(map.remove(credential).map(|_| ())),
            |map| !map.contains_key(credential),
        )?;
        match commit {
            Commit::Unchanged => Ok(StoreDeleteOutcome::AlreadyAbsent),
            Commit::Unconfirmed => Ok(StoreDeleteOutcome::DeletedUnconfirmed),
            Commit::Clean => {
                if self.landed_posture_confirmed() {
                    Ok(StoreDeleteOutcome::Deleted)
                } else {
                    Ok(StoreDeleteOutcome::DeletedUnconfirmed)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::client::StoreError as _StoreError;
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    // ---------- shared helpers ----------

    struct TestDir(crate::temp::TestDir);

    impl TestDir {
        fn new(tag: &str) -> TestDir {
            let dir = crate::temp::TestDir::new(&format!("gev-gevcard-test-{tag}"));
            let path = dir.path();
            // The directory posture rule refuses
            // group/other-writable directories;
            // model a compliant one explicitly
            // (an inherited umask of 0002 would
            // otherwise leave this 0775).
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            // Windows: inherited ACLs are the host's, not
            // the fixture's — judge the rule against a
            // deliberately controlled descriptor.
            #[cfg(windows)]
            winacl::apply_fixture_directory_descriptor(path).unwrap();
            TestDir(dir)
        }

        fn store(&self) -> FileCredentialStore {
            FileCredentialStore::new(self.0.join("gevcard.toml"))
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

    pub(crate) fn run_contract_suite<S: CredentialStore>(store: &S) {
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
    const TEST_PREFIX: &str = "gevcard::tests::";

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

    // ---------- E1 follow-up: posture on reads ----------

    /// Item 2/5: an existing store file with
    /// too-broad permissions under the right
    /// owner is repaired (tightened) and then
    /// verified — on the READ path, not only on
    /// writes.
    #[cfg(unix)]
    #[test]
    fn loose_existing_store_is_repaired_on_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TestDir::new("repair-read");
        let store = dir.store();
        store
            .put_credential(
                "main",
                &envelope("https://a.example", "fixture-secret-main"),
            )
            .unwrap();
        std::fs::set_permissions(&store.path, std::fs::Permissions::from_mode(0o644)).unwrap();
        // The read repairs the posture, then serves.
        let got = store.get_credential("main").unwrap();
        assert_eq!(got.secret().as_str(), "fixture-secret-main");
        let mode = std::fs::metadata(&store.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the read tightened the file");
        // And on the write path too.
        std::fs::set_permissions(&store.path, std::fs::Permissions::from_mode(0o640)).unwrap();
        store
            .put_credential("two", &envelope("https://b.example", "fixture-secret-two"))
            .unwrap();
        let mode = std::fs::metadata(&store.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// Item 3/5: the resolved store directory is
    /// verified on reads and writes alike; a
    /// group- or world-writable directory is
    /// refused (Integrity), never repaired.
    #[cfg(unix)]
    #[test]
    fn writable_store_directory_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TestDir::new("dir-posture");
        let store = dir.store();
        store
            .put_credential(
                "main",
                &envelope("https://a.example", "fixture-secret-main"),
            )
            .unwrap();
        for mode in [0o777, 0o775] {
            std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(
                store.get_credential("main"),
                Err(CredentialError::Integrity),
                "mode {mode:o} must refuse reads"
            );
            assert_eq!(
                store.put_credential("two", &envelope("https://b.example", "fixture-secret-two")),
                Err(CredentialError::Integrity),
                "mode {mode:o} must refuse writes"
            );
        }
        std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(store.get_credential("main").is_ok());
    }

    /// Item 5: a store path under a regular file
    /// (the "directory" cannot exist) surfaces
    /// as the typed Unavailable failure on both
    /// reads and writes — never a panic, never a
    /// silent success.
    #[test]
    fn store_under_a_regular_file_fails_typed() {
        let dir = TestDir::new("notdir");
        let blocker = dir.0.join("blocker");
        std::fs::write(&blocker, "not a directory").unwrap();
        let store = FileCredentialStore::new(blocker.join("gevcard.toml"));
        assert_eq!(
            store.get_credential("main"),
            Err(CredentialError::Unavailable)
        );
        assert_eq!(
            store.put_credential("main", &envelope("https://a.example", "fixture-secret")),
            Err(CredentialError::Unavailable)
        );
    }

    /// Item 5: the posture policy matrix over
    /// real metadata (the foreign-owner Refuse
    /// row needs a second uid — covered by the
    /// nobody-child test below).
    #[cfg(unix)]
    #[test]
    fn posture_policy_matrix() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TestDir::new("matrix");
        let dir_md = std::fs::metadata(&dir.0).unwrap();
        for (mode, want) in [
            (0o600, Posture::Sound),
            (0o400, Posture::Sound),
            (0o640, Posture::Repairable),
            (0o644, Posture::Repairable),
            (0o660, Posture::Repairable),
            (0o606, Posture::Repairable),
        ] {
            let file = dir.0.join(format!("f-{mode:o}"));
            std::fs::write(&file, "x").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
            let md = std::fs::metadata(&file).unwrap();
            assert_eq!(assess_file_posture(&md, &dir_md), want, "mode {mode:o}");
        }
        for (mode, ok) in [
            (0o755, true),
            (0o700, true),
            (0o775, false),
            (0o777, false),
            (0o757, false),
        ] {
            let sub = dir.0.join(format!("d-{mode:o}"));
            std::fs::create_dir(&sub).unwrap();
            std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(mode)).unwrap();
            let md = std::fs::metadata(&sub).unwrap();
            assert_eq!(assess_dir_posture(&md).is_ok(), ok, "dir mode {mode:o}");
        }
    }

    /// Item 4/5 at the store level: two
    /// processes writing the SAME credential.
    /// With verification inside the lock, every
    /// put reports a truthful Committed (the old
    /// second-transaction design could return
    /// CommittedUnconfirmed when the other
    /// writer landed between commit and verify);
    /// the final value is one writer's, whole.
    #[test]
    fn two_processes_same_credential_serialize_truthfully() {
        const TEST: &str = "two_processes_same_credential_serialize_truthfully";
        if let Some((role, dir)) = child_spec(TEST) {
            let store = FileCredentialStore::new(dir.join("gevcard.toml"));
            let secret = format!("fixture-secret-writer-{role}");
            for _ in 0..10 {
                match store.put_credential("shared", &envelope("https://a.example", &secret)) {
                    Ok(StoreWriteOutcome::Committed) => {}
                    other => {
                        eprintln!("child {role} put gave {other:?}");
                        std::process::exit(3);
                    }
                }
            }
            return;
        }
        let dir = TestDir::new("same-cred");
        let a = spawn_child(TEST, "a", &dir.0);
        let b = spawn_child(TEST, "b", &dir.0);
        for (child, what) in [(a, "writer a"), (b, "writer b")] {
            let output = wait_child(child, what);
            assert!(
                output.status.success(),
                "child ({what}) failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let store = dir.store();
        let got = store.get_credential("shared").unwrap();
        assert!(
            ["fixture-secret-writer-a", "fixture-secret-writer-b"].contains(&got.secret().as_str()),
            "the final value is one writer's whole envelope"
        );
    }

    /// Item 5 (Linux, root-gated): genuine
    /// cross-user posture outcomes, driven by
    /// re-running this test binary as `nobody`
    /// via setpriv. A foreign-owned store file
    /// is refused (Integrity) — never repaired,
    /// even when its mode is loose — and a store
    /// directory the user cannot write surfaces
    /// the typed Denied failure. Skips unless
    /// the suite runs as root (only root can
    /// manufacture a foreign owner here); Jojo's
    /// non-root runs skip it, and the policy
    /// matrix above covers the same-owner rows.
    #[cfg(target_os = "linux")]
    #[test]
    fn foreign_owner_and_denied_directory_as_nobody() {
        if effective_uid() != Some(0) {
            return;
        }
        use std::os::unix::fs::PermissionsExt as _;
        // SE2-B1 interaction: gev-owned test fixtures now live
        // beneath owner-only (0700) ancestors, which user
        // `nobody` cannot traverse — by design. This test's
        // whole purpose is cross-user access, so it stages in a
        // self-owned directory under the OS temp dir whose
        // ancestors it controls, with the same explicit modes.
        struct NobodyBase(std::path::PathBuf);
        impl Drop for NobodyBase {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let base = {
            let dir = std::env::temp_dir().join(format!(
                "gev-gevcard-nobody-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
            NobodyBase(dir)
        };
        // A copy of the test binary nobody can execute.
        let bin = base.0.join("gevcard-test-bin");
        std::fs::copy(std::env::current_exe().unwrap(), &bin).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        // None = setpriv could not run at all;
        // the test then skips (it only ever runs
        // meaningfully as root on Linux).
        let run_child = |role: &str| -> Option<std::process::Output> {
            std::process::Command::new("setpriv")
                .args(["--reuid=65534", "--regid=65534", "--clear-groups"])
                .arg(&bin)
                .args([
                    "gevcard::tests::nobody_store_child",
                    "--exact",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env("GEV_NOBODY_ROLE", role)
                .env("GEV_NOBODY_DIR", &base.0)
                .output()
                .ok()
        };

        let Some(setup) = run_child("setup") else {
            return;
        };
        assert!(
            setup.status.success(),
            "nobody setup child failed: {}",
            String::from_utf8_lossy(&setup.stderr)
        );

        // Plant the foreign-owned store files (as
        // root) inside nobody-owned directories.
        let planted = "# gevcard credential store\n\n[[credentials]]\nid = \"planted\"\norigin = \"https://a.example\"\nsecret = \"fixture-secret-planted\"\n";
        for (case, mode) in [("filecase", 0o600), ("broadcase", 0o644)] {
            let path = base.0.join(case).join("gevcard.toml");
            std::fs::write(&path, planted).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        // The denied directory: nobody owns it
        // but cannot write it.
        std::fs::set_permissions(
            base.0.join("deniedcase"),
            std::fs::Permissions::from_mode(0o555),
        )
        .unwrap();

        let check = run_child("check").expect("setpriv ran for setup");
        assert!(
            check.status.success(),
            "nobody check child failed: {}",
            String::from_utf8_lossy(&check.stderr)
        );
        let results = std::fs::read_to_string(base.0.join("results.txt")).unwrap();
        for want in [
            "filecase-get=Integrity",
            "filecase-put=Integrity",
            "broadcase-get=Integrity",
            "deniedcase-put=Denied",
            "okcase-get=Ok",
        ] {
            assert!(
                results.lines().any(|line| line == want),
                "missing `{want}` in nobody results:\n{results}"
            );
        }
    }

    /// The `nobody` child's entry point (see
    /// `foreign_owner_and_denied_directory_as_nobody`).
    /// Inert unless GEV_NOBODY_ROLE is set.
    #[cfg(target_os = "linux")]
    #[test]
    fn nobody_store_child() {
        use std::os::unix::fs::PermissionsExt as _;
        let Ok(role) = std::env::var("GEV_NOBODY_ROLE") else {
            return;
        };
        let base = PathBuf::from(std::env::var("GEV_NOBODY_DIR").unwrap());
        fn classify<T>(r: &Result<T, CredentialError>) -> String {
            match r {
                Ok(_) => "Ok".to_string(),
                Err(e) => format!("{e:?}"),
            }
        }
        match role.as_str() {
            "setup" => {
                for case in ["filecase", "broadcase", "deniedcase", "okcase"] {
                    let dir = base.join(case);
                    std::fs::create_dir_all(&dir).unwrap();
                    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
                }
                let store = FileCredentialStore::new(base.join("okcase").join("gevcard.toml"));
                store
                    .put_credential(
                        "planted",
                        &envelope("https://a.example", "fixture-secret-planted"),
                    )
                    .unwrap();
            }
            "check" => {
                let mut lines = Vec::new();
                let filecase = FileCredentialStore::new(base.join("filecase").join("gevcard.toml"));
                lines.push(format!(
                    "filecase-get={}",
                    classify(&filecase.get_credential("planted"))
                ));
                lines.push(format!(
                    "filecase-put={}",
                    classify(&filecase.put_credential(
                        "planted",
                        &envelope("https://a.example", "fixture-secret-new")
                    ))
                ));
                let broadcase =
                    FileCredentialStore::new(base.join("broadcase").join("gevcard.toml"));
                lines.push(format!(
                    "broadcase-get={}",
                    classify(&broadcase.get_credential("planted"))
                ));
                let deniedcase =
                    FileCredentialStore::new(base.join("deniedcase").join("gevcard.toml"));
                lines.push(format!(
                    "deniedcase-put={}",
                    classify(&deniedcase.put_credential(
                        "planted",
                        &envelope("https://a.example", "fixture-secret-new")
                    ))
                ));
                let okcase = FileCredentialStore::new(base.join("okcase").join("gevcard.toml"));
                lines.push(format!(
                    "okcase-get={}",
                    classify(&okcase.get_credential("planted"))
                ));
                std::fs::write(base.join("results.txt"), lines.join("\n")).unwrap();
            }
            other => panic!("unknown nobody role {other}"),
        }
    }
}

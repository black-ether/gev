//! Safe configuration persistence (A6c-1): the
//! locked, atomic read-modify-write transaction
//! that gev's configuration and state files will
//! be written through.
//!
//! **Toolchain requirement: Rust 1.89 or newer.**
//! The locking below uses the standard library's
//! `File::lock` / `try_lock` family (flock(2) on
//! Unix, `LockFileEx` on Windows), stabilized in
//! Rust 1.89. Neither Cargo.toml in this project
//! declares a `rust-version` floor today; if one
//! is ever declared it must be at least 1.89 for
//! this module to compile. No third-party
//! dependency is used (A6c dependency assessment:
//! fs2/fs4 merely wrap what std now exposes).
//!
//! The mechanism, per the A6c brief:
//!
//! - **One transaction, one file, complete
//!   cycle.** Resolve → ensure parent dir →
//!   acquire the lock → re-read the current bytes
//!   *inside* the lock → the caller's transform
//!   runs on those fresh bytes → atomic replace →
//!   release. The transform never sees a stale
//!   copy, and no caller can express "serialize
//!   my long-held copy over the file" — that is
//!   the lost-update hazard (amended D4) this
//!   stage exists to end.
//! - **A permanent sidecar lock file** per
//!   target, `<target>.lock`, opened (created if
//!   absent) and never deleted and never renamed.
//!   The target itself is never locked: atomic
//!   replacement swaps the target's identity, so
//!   a lock on it would exclude nobody; the
//!   sidecar's identity is stable across
//!   replacements, which is what makes lock +
//!   replace compose. **The `.lock` files must
//!   not be deleted while gev processes are
//!   running** (D-A6c-4): deleting one lets a
//!   second process create and lock a *different*
//!   sidecar inode while a first process holds
//!   the original, silently breaking exclusion.
//!   A leftover `.lock` file is otherwise inert —
//!   the lock itself is a kernel record tied to
//!   the open handle, so a holder that dies
//!   (crash, kill, power loss) releases it with
//!   the handle. Stale locks are impossible by
//!   construction; there is no PID file, no
//!   heartbeat, no abandonment heuristic.
//! - **Atomic replacement.** New bytes go to a
//!   uniquely named temp file in the same
//!   directory, are `sync_all`-ed, then renamed
//!   over the target; on Unix the parent directory
//!   is `sync_all`-ed after the rename so the
//!   rename itself is durable. No reader ever
//!   sees a torn target: at every instant the
//!   target is the old bytes or the new bytes.
//!   Platform asymmetries are stated, not papered
//!   over: on Windows, renaming over a file
//!   another process holds open can fail, so the
//!   replace retries a bounded number of times
//!   before returning a typed error; and Windows
//!   has no directory fsync, so post-rename
//!   durability there rests on the file fsync
//!   plus NTFS's journaled metadata.
//! - **Posture is the caller's policy.** The
//!   mechanism knows bytes, locks and renames —
//!   nothing about TOML, providers or
//!   credentials, and nothing about how a failure
//!   should be surfaced. Adopters choose per call
//!   site: *strict* (management and credential
//!   writes propagate the typed error as an
//!   explicit refusal) or *best-effort* (ordinary
//!   editor preferences skip on failure — but
//!   under D-A6c-2 the caller keeps the change
//!   dirty/pending and retries through its event
//!   loop; the mechanism supports that by never
//!   reporting success it did not achieve and by
//!   taking the contention deadline as a
//!   parameter: a provisional 100 ms for
//!   synchronous preference writes, 2 s for
//!   explicit management operations).
//!
//! Adoption: state.toml's writes ride the
//! transaction since A6c-2 (the state module); the
//! provider append and template creation adopt
//! it in A6c-3, and the shared path resolver
//! (`super::paths`) feeds it paths. The tests
//! at the bottom of this file — including the
//! two-process concurrency suite — pin the
//! mechanism itself.
//!
//! The A6e-E1 follow-up adds two narrow,
//! adopter-driven extensions, both inert unless
//! requested: a **post-commit verification
//! step** ([`transact_verified`]) — the caller
//! judges the committed bytes while the lock is
//! still held, so verification and commit are
//! one exclusion window — and a **Windows
//! temp-creation hook**
//! ([`TransactOpts::temp_create`]) for adopters
//! whose temp files must carry creation-time
//! properties std cannot express (gevcard's
//! protected DACL). Neither changes the
//! transaction's shape for existing adopters.

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Options for one transaction. Posture-neutral:
/// the deadline is the caller's contention
/// policy (D-A6c-2), and the file mode is a hook
/// for adopters that write secrets (gevcard,
/// A6e) — A6c's own adopters-to-be do not set it.
#[derive(Debug, Clone)]
pub struct TransactOpts {
    /// Maximum time to wait for the sidecar lock
    /// before the transaction fails with
    /// [`PersistError::LockContended`]. A zero
    /// deadline is a single attempt.
    pub deadline: Duration,
    /// Permission mode (Unix only) applied to the
    /// replacement file before it is renamed over
    /// the target, so a restricted file never
    /// exists at the target path with looser
    /// permissions. `None` keeps the process
    /// default (umask-filtered 0o666).
    #[cfg(unix)]
    pub mode: Option<u32>,
    /// Creation hook for the replacement temp
    /// file (Windows only). The mechanism creates
    /// the temp itself with std; an adopter that
    /// needs the temp to carry creation-time
    /// properties std cannot express — gevcard's
    /// protected DACL, applied through a
    /// `SECURITY_ATTRIBUTES` at `CreateFileW`
    /// time so the temp never exists with a
    /// broader descriptor — supplies this hook
    /// instead. The hook must create the file at
    /// the given path exclusively (failing if it
    /// already exists), empty, and positioned
    /// for writing; the mechanism then writes,
    /// syncs and renames it exactly as it does a
    /// std-created temp. A same-directory rename
    /// preserves the temp's security descriptor,
    /// so the landed file carries the hook's
    /// descriptor too.
    #[cfg(windows)]
    pub temp_create: Option<fn(&Path) -> io::Result<File>>,
}

impl TransactOpts {
    /// Options with the given contention
    /// deadline and no file-mode override.
    pub fn new(deadline: Duration) -> Self {
        TransactOpts {
            deadline,
            #[cfg(unix)]
            mode: None,
            #[cfg(windows)]
            temp_create: None,
        }
    }

    /// Set the Unix permission mode for the
    /// replacement file (see the field docs).
    #[cfg(unix)]
    pub fn with_mode(mut self, mode: u32) -> Self {
        self.mode = Some(mode);
        self
    }

    /// Set the Windows temp-creation hook (see
    /// the field docs).
    #[cfg(windows)]
    pub fn with_temp_create(mut self, create: fn(&Path) -> io::Result<File>) -> Self {
        self.temp_create = Some(create);
        self
    }
}

impl Default for TransactOpts {
    /// The brief's proposed default: a 2-second
    /// contention deadline — far longer than any
    /// legitimate transaction (a few KB, one
    /// fsync), short enough that a wedged holder
    /// surfaces as an error, not a freeze.
    fn default() -> Self {
        TransactOpts::new(Duration::from_secs(2))
    }
}

/// What a committed transaction did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactOutcome {
    /// The transform produced new bytes and they
    /// were atomically committed (with the full
    /// fsync discipline completed).
    Written,
    /// The transform returned "no change"; the
    /// file was not touched.
    Unchanged,
}

/// What a [`transact_verified`] call did: a
/// transaction whose caller supplied a
/// post-commit verification step (see that
/// function's docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifiedOutcome {
    /// The transform's bytes were committed and
    /// the verification step, run under the same
    /// lock after the commit, confirmed them.
    Verified,
    /// The bytes **were committed** — the target
    /// holds them — but verification did not
    /// confirm: the checker's verdict was
    /// negative, or the committed bytes could
    /// not be re-read under the lock. Like
    /// [`PersistError::PostCommitDurability`],
    /// this must never be reported as "nothing
    /// was written"; it is the committed-but-
    /// unconfirmed class, at the outcome level.
    Unconfirmed,
    /// The transform returned "no change"; the
    /// file was not touched and no verification
    /// ran.
    Unchanged,
}

/// What an [`append_locked`] call did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppendOutcome<V> {
    /// The gate produced a block and it was
    /// committed after the original bytes.
    Appended,
    /// The gate refused; nothing was written.
    /// Carries the gate's verdict.
    Refused(V),
}

/// A persistence failure. The variants are the
/// A6c error taxonomy; the load-bearing split
/// (amendment 5) is between failures *before*
/// the atomic replace commits — the target is
/// untouched — and [`PostCommitDurability`],
/// where the new bytes **are** the file and
/// only the durability confirmation failed.
///
/// [`PostCommitDurability`]: PersistError::PostCommitDurability
#[derive(Debug)]
pub enum PersistError<E> {
    /// The sidecar lock file could not be opened
    /// or created, or the lock syscall itself
    /// failed (e.g. permissions in the config
    /// directory). Nothing was read or written.
    LockUnavailable(io::Error),
    /// The lock was not acquired within the
    /// deadline because another process holds
    /// it. Nothing was read or written.
    LockContended,
    /// The target could not be re-read inside
    /// the lock (permissions, I/O). Nothing was
    /// written. (An absent target is not an
    /// error: the transform receives `None`.)
    ReadFailed(io::Error),
    /// Text transaction only: the target's fresh
    /// bytes are not valid UTF-8, so there is no
    /// text to hand the transform. Nothing was
    /// written. Format-level malformedness (an
    /// unparseable TOML document, say) is the
    /// adopter's own error, reported through
    /// [`Aborted`] — the mechanism is
    /// format-agnostic.
    ///
    /// [`Aborted`]: PersistError::Aborted
    MalformedContent,
    /// The transform refused (returned the
    /// adopter's error). The target is
    /// untouched.
    Aborted(E),
    /// A failure before the atomic replace
    /// committed: parent-directory creation,
    /// temp-file creation/write/fsync, or the
    /// rename itself (including a Windows
    /// replace still blocked after the bounded
    /// retry). The target is untouched and the
    /// temp file was removed best-effort.
    PreCommit(io::Error),
    /// The rename committed — **the new bytes
    /// are the file** — but the post-commit
    /// durability step (the Unix directory
    /// fsync) failed. Callers must not treat
    /// this as "nothing was written".
    PostCommitDurability(io::Error),
}

impl<E> PersistError<E> {
    fn map_aborted<F>(self, f: impl FnOnce(E) -> F) -> PersistError<F> {
        match self {
            PersistError::LockUnavailable(e) => PersistError::LockUnavailable(e),
            PersistError::LockContended => PersistError::LockContended,
            PersistError::ReadFailed(e) => PersistError::ReadFailed(e),
            PersistError::MalformedContent => PersistError::MalformedContent,
            PersistError::Aborted(e) => PersistError::Aborted(f(e)),
            PersistError::PreCommit(e) => PersistError::PreCommit(e),
            PersistError::PostCommitDurability(e) => PersistError::PostCommitDurability(e),
        }
    }
}

impl<E: std::fmt::Debug> std::fmt::Display for PersistError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PersistError::LockUnavailable(e) => {
                write!(f, "could not open or lock the persistence lock file: {e}")
            }
            PersistError::LockContended => {
                write!(f, "another gev process is updating this file")
            }
            PersistError::ReadFailed(e) => {
                write!(f, "could not re-read the file inside the lock: {e}")
            }
            PersistError::MalformedContent => {
                write!(f, "the file's contents are not valid UTF-8")
            }
            PersistError::Aborted(e) => write!(f, "the update was refused: {e:?}"),
            PersistError::PreCommit(e) => {
                write!(f, "the update failed before it was committed: {e}")
            }
            PersistError::PostCommitDurability(e) => {
                write!(f, "the update was committed but its durability could not be confirmed: {e}")
            }
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for PersistError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PersistError::LockUnavailable(e)
            | PersistError::ReadFailed(e)
            | PersistError::PreCommit(e)
            | PersistError::PostCommitDurability(e) => Some(e),
            PersistError::Aborted(e) => Some(e),
            PersistError::LockContended | PersistError::MalformedContent => None,
        }
    }
}

/// The sidecar lock path for a target: the
/// target's path with `.lock` appended, beside
/// the target. See the module docs for why the
/// sidecar is never deleted.
fn lock_path_for(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
}

/// The temp path for one replacement attempt:
/// `.<name>.tmp-<pid>-<counter>` in the target's
/// directory (same filesystem — a cross-device
/// rename is a copy, not a rename).
fn temp_path_for(path: &Path, parent: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = std::ffi::OsString::from(".");
    if let Some(file_name) = path.file_name() {
        name.push(file_name);
    }
    name.push(format!(".tmp-{}-{}", std::process::id(), n));
    parent.join(name)
}

/// The prefix every temp file for this target
/// starts with; the stale-temp sweep matches on
/// it while holding the lock (so it can never
/// remove a live writer's temp — a live writer
/// holds the lock this transaction just took).
fn temp_prefix_for(path: &Path) -> String {
    match path.file_name() {
        Some(name) => format!(".{}.tmp-", name.to_string_lossy()),
        None => ".tmp-".to_string(),
    }
}

/// Acquire the sidecar lock with a bounded
/// wait: `try_lock` in a short-backoff loop
/// until the deadline, then `LockContended`.
/// A zero deadline is a single attempt.
fn acquire_lock<E>(lock_file: &File, deadline: Duration) -> Result<(), PersistError<E>> {
    let start = Instant::now();
    loop {
        match lock_file.try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::WouldBlock) => {
                if start.elapsed() >= deadline {
                    return Err(PersistError::LockContended);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(PersistError::LockUnavailable(e));
            }
        }
    }
}

/// A held advisory lock on a target's sidecar,
/// as a standalone guard (A6f-3): the same lock
/// the transactions take, exposed for an adopter
/// whose critical section spans *several*
/// transactions (the provider-management layer
/// serializes whole operations that compose
/// transactions on two different files). The
/// lock is held while the guard lives and
/// released when it drops — the handle closing
/// is the release, exactly as in a transaction,
/// and a dying process releases it the same way,
/// via the OS. The target file itself is never
/// read or written through this API; only its
/// sidecar is opened (created if absent) and
/// locked. The sidecar is never deleted (the
/// module docs' rule).
pub struct LockGuard {
    _file: File,
}

/// Acquire the sidecar lock for `path` as a
/// standalone advisory guard, waiting at most
/// `deadline` (the [`acquire_lock`] discipline:
/// a bounded `try_lock` loop, then
/// [`PersistError::LockContended`]; an
/// unopenable sidecar is
/// [`PersistError::LockUnavailable`]). The
/// target's parent directory is created if
/// absent, as a transaction would create it.
pub fn acquire_lock_guard(
    path: &Path,
    deadline: Duration,
) -> Result<LockGuard, PersistError<std::convert::Infallible>> {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent).map_err(PersistError::PreCommit)?;
    }
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path_for(path))
        .map_err(PersistError::LockUnavailable)?;
    acquire_open_lock_guard(lock_file, deadline)
}

/// Take the same bounded advisory lock on a sidecar already opened and
/// validated by a caller with its own path and file-type checks.
pub fn acquire_open_lock_guard(
    lock_file: File,
    deadline: Duration,
) -> Result<LockGuard, PersistError<std::convert::Infallible>> {
    acquire_lock(&lock_file, deadline)?;
    Ok(LockGuard { _file: lock_file })
}

/// Remove orphaned temp files for this target,
/// best-effort. Called with the lock held, after
/// acquisition and before this transaction
/// creates its own temp.
fn sweep_stale_temps(path: &Path, parent: &Path) {
    let prefix = temp_prefix_for(path);
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Rename the temp over the target. Unix:
/// `rename(2)` replaces atomically, including
/// over a file another process holds open.
/// Windows: the same `MoveFileEx`
/// replace-existing semantics, except that
/// renaming over a file another process holds
/// open can fail — so the replace retries a
/// bounded number of times before giving up.
fn rename_replace(temp: &Path, target: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut last_err = None;
        for attempt in 0..8 {
            match std::fs::rename(temp, target) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_err = Some(e);
                    if attempt < 7 {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
            }
        }
        Err(last_err.expect("at least one rename attempt"))
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(temp, target)
    }
}

/// Fsync the parent directory so the rename
/// itself is durable (Unix only; Windows has
/// no equivalent — see the module docs).
#[cfg(unix)]
fn sync_parent_dir(parent: &Path) -> io::Result<()> {
    let dir = if parent.as_os_str().is_empty() {
        File::open(".")?
    } else {
        File::open(parent)?
    };
    dir.sync_all()
}

/// The core's own outcome: the public
/// [`TransactOutcome`] plus the committed-but-
/// unconfirmed case only a verification step
/// can produce.
enum CoreOutcome {
    Written,
    WrittenUnconfirmed,
    Unchanged,
}

/// Create the replacement temp file. The
/// Windows creation hook (see
/// [`TransactOpts::temp_create`]) replaces the
/// std creation when an adopter supplies one;
/// every other case is std `create_new`, with
/// the Unix mode applied at creation and
/// re-asserted through the open handle, so a
/// restricted temp never exists with looser
/// permissions.
fn create_temp(temp: &Path, opts: &TransactOpts) -> io::Result<File> {
    #[cfg(windows)]
    if let Some(create) = opts.temp_create {
        return create(temp);
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if let Some(mode) = opts.mode {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(mode);
    }
    let file = options.open(temp)?;
    #[cfg(unix)]
    if let Some(mode) = opts.mode {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    Ok(file)
}

/// The byte-level transaction core. The
/// transform receives the fresh bytes (`None`
/// = target absent) and returns the replacement
/// bytes, `None` for "no change", or aborts
/// with a fully-typed [`PersistError`] (the
/// public wrappers map adopter errors into
/// [`PersistError::Aborted`]).
///
/// `verify`, when supplied, is the post-commit
/// verification step (A6e-E1 follow-up): after
/// the rename and the durability step, with the
/// sidecar lock **still held**, the core
/// re-reads the target and hands the committed
/// bytes to the checker, whose verdict decides
/// between [`CoreOutcome::Written`] and
/// [`CoreOutcome::WrittenUnconfirmed`]. Because
/// the lock is held throughout, no other
/// transaction can commit between this commit
/// and its verification — the gap a separate
/// verification transaction would leave.
fn transact_core<E, V>(
    path: &Path,
    opts: &TransactOpts,
    transform: impl FnOnce(Option<&[u8]>) -> Result<Option<Vec<u8>>, PersistError<E>>,
    verify: Option<V>,
) -> Result<CoreOutcome, PersistError<E>>
where
    V: FnOnce(Option<&[u8]>) -> bool,
{
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent).map_err(PersistError::PreCommit)?;
    }

    // Open (creating if absent) the sidecar and
    // hold the lock across the whole cycle. The
    // handle dropping at scope exit is the
    // release; a dying process releases it the
    // same way, via the OS.
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path_for(path))
        .map_err(PersistError::LockUnavailable)?;
    acquire_lock(&lock_file, opts.deadline)?;

    sweep_stale_temps(path, parent);

    let current = match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(PersistError::ReadFailed(e)),
    };

    let new_bytes = match transform(current.as_deref())? {
        Some(bytes) => bytes,
        None => return Ok(CoreOutcome::Unchanged),
    };

    // Atomic replace: temp in the same
    // directory, fsync, rename, (Unix) dir fsync.
    let temp = temp_path_for(path, parent);
    let write_temp = (|| -> io::Result<()> {
        let mut file = create_temp(&temp, opts)?;
        file.write_all(&new_bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_temp {
        let _ = std::fs::remove_file(&temp);
        return Err(PersistError::PreCommit(e));
    }
    if let Err(e) = rename_replace(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(PersistError::PreCommit(e));
    }
    #[cfg(unix)]
    if let Err(e) = sync_parent_dir(parent) {
        // The rename already committed: the new
        // bytes ARE the file. This failure is
        // about durability only, and is reported
        // as its own kind (amendment 5).
        return Err(PersistError::PostCommitDurability(e));
    }
    // Post-commit verification, still under the
    // lock (the handle drops only when this
    // function returns): re-read the committed
    // bytes and let the checker judge them. A
    // re-read failure leaves the checker nothing
    // to judge, so it is unconfirmed outright.
    match verify {
        None => Ok(CoreOutcome::Written),
        Some(check) => {
            let confirmed = match std::fs::read(path) {
                Ok(bytes) => check(Some(&bytes)),
                Err(_) => false,
            };
            if confirmed {
                Ok(CoreOutcome::Written)
            } else {
                Ok(CoreOutcome::WrittenUnconfirmed)
            }
        }
    }
}

/// Run one locked read-modify-write transaction
/// on a text file. The transform receives the
/// file's fresh contents (`None` = absent) and
/// returns the new contents, `Ok(None)` for
/// "no change", or `Err` to refuse — the
/// adopter's error is carried in
/// [`PersistError::Aborted`], and fresh bytes
/// that are not valid UTF-8 fail with
/// [`PersistError::MalformedContent`] before
/// the transform runs. The path is taken as
/// given: this mechanism resolves no paths and
/// hardcodes none (the shared resolver is
/// A6c-3's stage).
pub fn transact<E>(
    path: &Path,
    opts: &TransactOpts,
    transform: impl FnOnce(Option<&str>) -> Result<Option<String>, E>,
) -> Result<TransactOutcome, PersistError<E>> {
    let outcome = transact_core(
        path,
        opts,
        |current| {
            let text = match current {
                None => None,
                Some(bytes) => {
                    Some(std::str::from_utf8(bytes).map_err(|_| PersistError::MalformedContent)?)
                }
            };
            transform(text)
                .map(|next| next.map(String::into_bytes))
                .map_err(PersistError::Aborted)
        },
        None::<fn(Option<&[u8]>) -> bool>,
    )?;
    Ok(match outcome {
        CoreOutcome::Written | CoreOutcome::WrittenUnconfirmed => TransactOutcome::Written,
        CoreOutcome::Unchanged => TransactOutcome::Unchanged,
    })
}

/// The byte-level form of [`transact`], for
/// adopters whose contents are not text. No
/// UTF-8 condition is imposed.
pub fn transact_bytes<E>(
    path: &Path,
    opts: &TransactOpts,
    transform: impl FnOnce(Option<&[u8]>) -> Result<Option<Vec<u8>>, E>,
) -> Result<TransactOutcome, PersistError<E>> {
    let outcome = transact_core(
        path,
        opts,
        |current| transform(current).map_err(PersistError::Aborted),
        None::<fn(Option<&[u8]>) -> bool>,
    )?;
    Ok(match outcome {
        CoreOutcome::Written | CoreOutcome::WrittenUnconfirmed => TransactOutcome::Written,
        CoreOutcome::Unchanged => TransactOutcome::Unchanged,
    })
}

/// A text transaction with a post-commit
/// verification step (A6e-E1 follow-up): like
/// [`transact`], except that after the new
/// bytes are committed — and before the sidecar
/// lock is released — the mechanism re-reads
/// the target under the same lock and hands the
/// committed text to `verify`. The checker's
/// verdict decides between
/// [`VerifiedOutcome::Verified`] and
/// [`VerifiedOutcome::Unconfirmed`]; committed
/// bytes that are not valid UTF-8, or that
/// cannot be re-read, are unconfirmed without
/// consulting the checker.
///
/// The point of running verification inside
/// this transaction rather than in a second one
/// is exclusion: while the lock is held, no
/// other transaction can commit, so the bytes
/// verified are exactly the bytes this
/// transaction committed — an intervening
/// modification of the same entry cannot slip
/// between commit and verification and make a
/// stale verdict look fresh. The checker is a
/// persistence-level predicate over the
/// committed text; what "confirmed" means for a
/// given file format is the adopter's business.
pub fn transact_verified<E>(
    path: &Path,
    opts: &TransactOpts,
    transform: impl FnOnce(Option<&str>) -> Result<Option<String>, E>,
    verify: impl FnOnce(&str) -> bool,
) -> Result<VerifiedOutcome, PersistError<E>> {
    let check = |bytes: Option<&[u8]>| -> bool {
        match bytes {
            Some(bytes) => match std::str::from_utf8(bytes) {
                Ok(text) => verify(text),
                Err(_) => false,
            },
            None => false,
        }
    };
    let outcome = transact_core(
        path,
        opts,
        |current| {
            let text = match current {
                None => None,
                Some(bytes) => {
                    Some(std::str::from_utf8(bytes).map_err(|_| PersistError::MalformedContent)?)
                }
            };
            transform(text)
                .map(|next| next.map(String::into_bytes))
                .map_err(PersistError::Aborted)
        },
        Some(check),
    )?;
    Ok(match outcome {
        CoreOutcome::Written => VerifiedOutcome::Verified,
        CoreOutcome::WrittenUnconfirmed => VerifiedOutcome::Unconfirmed,
        CoreOutcome::Unchanged => VerifiedOutcome::Unchanged,
    })
}

/// Append-by-replacement (amendment 1): under
/// the same lock and atomic replace as
/// [`transact`], read the original bytes, let
/// `gate` inspect them and either refuse with
/// its verdict or produce the block to append;
/// the committed file is the original bytes
/// with the block concatenated — every original
/// byte preserved, logically append-only, and
/// **not** a general TOML writer: the gate is
/// the adopter's unchanged safety predicate
/// (the A6a group-4 matrix is its contract) and
/// this function contributes only the locking
/// and the safe replacement the physical
/// in-place append lacked.
pub fn append_locked<V>(
    path: &Path,
    opts: &TransactOpts,
    gate: impl FnOnce(Option<&str>) -> Result<String, V>,
) -> Result<AppendOutcome<V>, PersistError<std::convert::Infallible>> {
    let mut verdict: Option<V> = None;
    let outcome = transact::<std::convert::Infallible>(path, opts, |current| {
        match gate(current) {
            Ok(block) => {
                let mut next = current.unwrap_or("").to_string();
                next.push_str(&block);
                Ok(Some(next))
            }
            Err(v) => {
                verdict = Some(v);
                Ok(None)
            }
        }
    });
    match outcome {
        Ok(TransactOutcome::Written) => Ok(AppendOutcome::Appended),
        Ok(TransactOutcome::Unchanged) => match verdict {
            Some(v) => Ok(AppendOutcome::Refused(v)),
            None => unreachable!("a transaction that changed nothing had a refusing gate"),
        },
        Err(e) => Err(e.map_aborted(|infallible| match infallible {})),
    }
}

/// Create a file only if it does not already
/// exist (the template discipline of W3/W4,
/// formalized): writes `bytes` into absence
/// and reports whether it created. An existing
/// file is never touched. If the write fails,
/// the partial file is removed best-effort so
/// a later attempt can retry the creation
/// rather than finding a truncated file that
/// merely exists.
pub fn create_new_file(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let mut file = match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e),
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    match written {
        Ok(()) => Ok(true),
        Err(e) => {
            drop(file);
            let _ = std::fs::remove_file(path);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------- shared helpers ----------

    /// A unique temp directory per test, removed
    /// on drop (including on panic).
    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> TestDir {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "gev-persist-test-{}-{}-{}",
                std::process::id(),
                tag,
                n
            ));
            std::fs::create_dir_all(&dir).unwrap();
            TestDir(dir)
        }

        fn target(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn opts() -> TransactOpts {
        TransactOpts::default()
    }

    /// Names in `dir` other than the target and
    /// its lock file: temp residue shows up here.
    fn residue(dir: &TestDir, target_name: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&dir.0)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != target_name && n != &format!("{target_name}.lock"))
            .collect();
        names.sort();
        names
    }

    /// Replace the `key = …` line in the test
    /// fixture format (or append it), preserving
    /// every other line. The transforms in the
    /// concurrency suite are built from this:
    /// each writer owns its key, so disjointness
    /// is by construction.
    fn set_line(text: &str, key: &str, value: &str) -> String {
        let prefix = format!("{key} = ");
        let mut out = String::new();
        let mut done = false;
        for line in text.lines() {
            if line.starts_with(&prefix) {
                out.push_str(&prefix);
                out.push_str(value);
                out.push('\n');
                done = true;
            } else {
                out.push_str(line);
                out.push('\n');
            }
        }
        if !done {
            out.push_str(&prefix);
            out.push_str(value);
            out.push('\n');
        }
        out
    }

    fn line_value(text: &str, key: &str) -> Option<String> {
        let prefix = format!("{key} = ");
        text.lines()
            .find(|l| l.starts_with(&prefix))
            .map(|l| l[prefix.len()..].to_string())
    }

    // ---------- unit tests ----------

    #[test]
    fn transact_creates_an_absent_file() {
        let dir = TestDir::new("create");
        let target = dir.target("state.toml");
        let outcome = transact(&target, &opts(), |current| {
            assert_eq!(current, None);
            Ok::<_, String>(Some("a = 1\n".to_string()))
        })
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Written);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a = 1\n");
        // The sidecar lock file exists and is
        // left in place (D-A6c-4: permanent).
        assert!(lock_path_for(&target).exists());
        assert_eq!(residue(&dir, "state.toml"), Vec::<String>::new());
    }

    #[test]
    fn transact_rereads_and_replaces_existing() {
        let dir = TestDir::new("replace");
        let target = dir.target("state.toml");
        std::fs::write(&target, "a = 1\n").unwrap();
        let outcome = transact(&target, &opts(), |current| {
            assert_eq!(current, Some("a = 1\n"));
            Ok::<_, String>(Some(set_line(current.unwrap(), "a", "2")))
        })
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Written);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a = 2\n");
    }

    #[test]
    fn transact_no_change_writes_nothing() {
        let dir = TestDir::new("nochange");
        let target = dir.target("state.toml");
        std::fs::write(&target, "a = 1\n").unwrap();
        let outcome = transact(&target, &opts(), |current| {
            assert_eq!(current, Some("a = 1\n"));
            Ok::<_, String>(None)
        })
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Unchanged);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a = 1\n");
        assert_eq!(residue(&dir, "state.toml"), Vec::<String>::new());
    }

    #[test]
    fn transact_aborted_transform_leaves_target_untouched() {
        let dir = TestDir::new("abort");
        let target = dir.target("state.toml");
        std::fs::write(&target, "a = 1\n").unwrap();
        let err = transact(&target, &opts(), |_current| {
            Err::<Option<String>, _>("malformed for the adopter")
        })
        .unwrap_err();
        match err {
            PersistError::Aborted(e) => assert_eq!(e, "malformed for the adopter"),
            other => panic!("expected Aborted, got {other:?}"),
        }
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a = 1\n");
        assert_eq!(residue(&dir, "state.toml"), Vec::<String>::new());
    }

    #[test]
    fn transact_text_rejects_non_utf8_as_malformed() {
        let dir = TestDir::new("malformed");
        let target = dir.target("state.toml");
        std::fs::write(&target, [0xff, 0xfe, b'a']).unwrap();
        let err = transact::<String>(&target, &opts(), |_current| {
            panic!("the transform must not run on malformed content");
        })
        .unwrap_err();
        assert!(matches!(err, PersistError::MalformedContent), "got {err:?}");
        assert_eq!(std::fs::read(&target).unwrap(), [0xff, 0xfe, b'a']);
    }

    #[test]
    fn transact_bytes_round_trips_binary() {
        let dir = TestDir::new("bytes");
        let target = dir.target("blob.bin");
        let outcome = transact_bytes(&target, &opts(), |current| {
            assert_eq!(current, None);
            Ok::<_, String>(Some(vec![0x00, 0xff, 0x10, 0x80]))
        })
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Written);
        assert_eq!(std::fs::read(&target).unwrap(), [0x00, 0xff, 0x10, 0x80]);
        // The byte form imposes no UTF-8
        // condition on the way back either.
        let outcome = transact_bytes(&target, &opts(), |current| {
            assert_eq!(current, Some(&[0x00, 0xff, 0x10, 0x80][..]));
            Ok::<_, String>(Some(vec![0x01]))
        })
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Written);
        assert_eq!(std::fs::read(&target).unwrap(), [0x01]);
    }

    #[test]
    fn append_locked_appends_by_replacement_preserving_bytes() {
        let dir = TestDir::new("append");
        let target = dir.target("ai.toml");
        // No trailing newline: the preservation
        // claim is byte-exact, not line-based.
        let original = "model = \"x\"";
        std::fs::write(&target, original).unwrap();
        let outcome = append_locked(&target, &opts(), |current| {
            assert_eq!(current, Some(original));
            Ok::<_, String>("\n[[providers]]\nname = \"p\"\n".to_string())
        })
        .unwrap();
        assert_eq!(outcome, AppendOutcome::Appended);
        let after = std::fs::read_to_string(&target).unwrap();
        assert_eq!(after, format!("{original}\n[[providers]]\nname = \"p\"\n"));
        assert!(after.starts_with(original), "every original byte preserved");
        assert_eq!(residue(&dir, "ai.toml"), Vec::<String>::new());
    }

    #[test]
    fn append_locked_gate_refusal_writes_nothing() {
        let dir = TestDir::new("append-refuse");
        let target = dir.target("ai.toml");
        std::fs::write(&target, "[table]\n").unwrap();
        let outcome = append_locked(&target, &opts(), |current| {
            assert_eq!(current, Some("[table]\n"));
            Err::<String, _>("foreign table present")
        })
        .unwrap();
        assert_eq!(outcome, AppendOutcome::Refused("foreign table present"));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "[table]\n");
        assert_eq!(residue(&dir, "ai.toml"), Vec::<String>::new());
    }

    #[test]
    fn append_locked_absent_file_is_the_gates_decision() {
        let dir = TestDir::new("append-absent");
        let target = dir.target("ai.toml");
        // Today's semantics, encoded by the
        // gate: a missing file cannot be
        // appended to.
        let outcome = append_locked(&target, &opts(), |current| {
            assert_eq!(current, None);
            Err::<String, _>("no file")
        })
        .unwrap();
        assert_eq!(outcome, AppendOutcome::Refused("no file"));
        assert!(!target.exists());
        // A gate that accepts absence creates
        // the file from the block alone.
        let outcome = append_locked(&target, &opts(), |current| {
            assert_eq!(current, None);
            Ok::<_, String>("[[providers]]\n".to_string())
        })
        .unwrap();
        assert_eq!(outcome, AppendOutcome::Appended);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "[[providers]]\n");
    }

    #[test]
    fn create_new_file_creates_exactly_once() {
        let dir = TestDir::new("createnew");
        let target = dir.target("theme.toml");
        assert!(create_new_file(&target, b"# template\n").unwrap());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "# template\n");
        assert!(!create_new_file(&target, b"# other\n").unwrap());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "# template\n");
    }

    #[test]
    fn contention_deadline_returns_typed_lock_contended() {
        let dir = TestDir::new("contend");
        let target = dir.target("state.toml");
        std::fs::write(&target, "a = 1\n").unwrap();
        // Hold the sidecar lock on a separate
        // handle (flock/LockFileEx locks are
        // per-handle: a second open contends
        // even within one process).
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path_for(&target))
            .unwrap();
        lock_file.lock().unwrap();
        let err = transact(
            &target,
            &TransactOpts::new(Duration::from_millis(150)),
            |_current| Ok::<_, String>(Some("a = 2\n".to_string())),
        )
        .unwrap_err();
        assert!(matches!(err, PersistError::LockContended), "got {err:?}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a = 1\n");
        // After release the same transaction
        // goes through.
        lock_file.unlock().unwrap();
        drop(lock_file);
        let outcome = transact(&target, &opts(), |current| {
            Ok::<_, String>(Some(set_line(current.unwrap(), "a", "2")))
        })
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Written);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a = 2\n");
    }

    // ---------- post-commit verification hook
    // (A6e-E1 follow-up) ----------

    #[test]
    fn transact_verified_confirms_the_committed_bytes() {
        let dir = TestDir::new("verify-ok");
        let target = dir.target("state.toml");
        std::fs::write(&target, "a = 1\n").unwrap();
        let outcome = transact_verified(
            &target,
            &opts(),
            |current| Ok::<_, String>(Some(set_line(current.unwrap(), "a", "2"))),
            |committed| committed == "a = 2\n",
        )
        .unwrap();
        assert_eq!(outcome, VerifiedOutcome::Verified);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a = 2\n");
    }

    #[test]
    fn transact_verified_negative_verdict_is_unconfirmed_not_failed() {
        let dir = TestDir::new("verify-no");
        let target = dir.target("state.toml");
        std::fs::write(&target, "a = 1\n").unwrap();
        let outcome = transact_verified(
            &target,
            &opts(),
            |current| Ok::<_, String>(Some(set_line(current.unwrap(), "a", "2"))),
            |_committed| false,
        )
        .unwrap();
        // Unconfirmed is an outcome, not an
        // error — and the bytes DID commit.
        assert_eq!(outcome, VerifiedOutcome::Unconfirmed);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a = 2\n");
    }

    #[test]
    fn transact_verified_no_change_skips_the_checker() {
        let dir = TestDir::new("verify-skip");
        let target = dir.target("state.toml");
        std::fs::write(&target, "a = 1\n").unwrap();
        let outcome = transact_verified(
            &target,
            &opts(),
            |_current| Ok::<_, String>(None),
            |_committed| panic!("no commit happened, so no verification may run"),
        )
        .unwrap();
        assert_eq!(outcome, VerifiedOutcome::Unchanged);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a = 1\n");
    }

    /// The load-bearing property of the hook:
    /// the checker runs while the transaction's
    /// lock is still held. Proven from inside
    /// the checker itself — a second handle on
    /// the sidecar cannot acquire the lock at
    /// that moment (flock/LockFileEx locks are
    /// per-handle, so this holds within one
    /// process).
    #[test]
    fn transact_verified_checker_runs_under_the_lock() {
        let dir = TestDir::new("verify-lock");
        let target = dir.target("state.toml");
        std::fs::write(&target, "a = 1\n").unwrap();
        let lock_path = lock_path_for(&target);
        let outcome = transact_verified(
            &target,
            &opts(),
            |current| Ok::<_, String>(Some(set_line(current.unwrap(), "a", "2"))),
            |_committed| {
                let second = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&lock_path)
                    .unwrap();
                match second.try_lock() {
                    Err(std::fs::TryLockError::WouldBlock) => true,
                    other => panic!("the lock must be held during verification, got {other:?}"),
                }
            },
        )
        .unwrap();
        assert_eq!(outcome, VerifiedOutcome::Verified);
    }

    #[cfg(unix)]
    #[test]
    fn transact_mode_applies_to_the_replacement() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TestDir::new("mode");
        let target = dir.target("gevcard.toml");
        let outcome = transact(
            &target,
            &TransactOpts::default().with_mode(0o600),
            |current| {
                assert_eq!(current, None);
                Ok::<_, String>(Some("secret = 1\n".to_string()))
            },
        )
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Written);
        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// The D-A6c-5 measurement: full transaction
    /// latency (lock + fresh read + temp write +
    /// fsync + rename + directory fsync) on this
    /// machine. Asserts only correctness — that
    /// every transaction landed — and prints the
    /// median for the record (`--nocapture`).
    /// This is the figure the 100 ms editor
    /// contention deadline lives against.
    #[test]
    fn transaction_latency_measurement() {
        let dir = TestDir::new("latency");
        let target = dir.target("state.toml");
        std::fs::write(&target, "n = 0\n").unwrap();
        const SAMPLES: u32 = 51;
        let mut durations = Vec::new();
        for i in 1..=SAMPLES {
            let start = Instant::now();
            let outcome = transact(&target, &opts(), |current| {
                Ok::<_, String>(Some(set_line(current.unwrap(), "n", &i.to_string())))
            })
            .unwrap();
            durations.push(start.elapsed());
            assert_eq!(outcome, TransactOutcome::Written);
        }
        assert_eq!(
            line_value(&std::fs::read_to_string(&target).unwrap(), "n").as_deref(),
            Some("51")
        );
        durations.sort();
        let median = durations[SAMPLES as usize / 2];
        eprintln!(
            "persist transaction latency: median {median:?} over {SAMPLES} full transactions (fsync discipline on)"
        );
    }

    // ---------- two-process concurrency suite ----------
    //
    // The claim being proven is *cross-process*
    // exclusion, so the writers are child
    // processes: this test binary re-executed
    // with `--exact` on the one test, an env
    // var selecting the child role. Coordination
    // is by rendezvous files (markers, gates,
    // result files), never by timing: every
    // assertion below holds under every
    // interleaving of a correct implementation,
    // which is what makes the suite
    // deterministic. A child whose role env is
    // absent or names another test runs the
    // parent body — that cannot happen in
    // practice (the parent spawns `--exact`
    // with the matching role), and the parents'
    // side-effect assertions (markers, final
    // file contents) fail loudly if a child
    // never ran its role.

    const CHILD_ENV: &str = "GEV_PERSIST_CHILD";
    const CHILD_DIR_ENV: &str = "GEV_PERSIST_CHILD_DIR";
    const TEST_PREFIX: &str = "persist::tests::";

    /// If this process is a spawned child for
    /// `test`, return its (role, dir); the
    /// caller then runs the child body, which
    /// exits the process itself.
    fn child_spec(test: &str) -> Option<(String, PathBuf)> {
        let spec = std::env::var(CHILD_ENV).ok()?;
        let (name, role) = spec.split_once(':')?;
        if name != test {
            return None;
        }
        let dir = PathBuf::from(std::env::var(CHILD_DIR_ENV).ok()?);
        Some((role.to_string(), dir))
    }

    fn spawn_child(test: &str, role: &str, dir: &Path) -> std::process::Child {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{TEST_PREFIX}{test}"), "--test-threads=1"])
            .env(CHILD_ENV, format!("{test}:{role}"))
            .env(CHILD_DIR_ENV, dir)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// Wait for a child with a bound, so a bug
    /// fails the test instead of hanging the
    /// suite.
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

    fn assert_child_ok(output: &std::process::Output, what: &str) {
        assert!(
            output.status.success(),
            "child ({what}) failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Poll for a rendezvous file. This is a
    /// wait for a state another process
    /// *guarantees* to reach, not a timing
    /// assumption: the assertions never depend
    /// on how long it takes.
    fn wait_for_file(path: &Path, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !path.exists() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_for_gate(dir: &Path) {
        wait_for_file(&dir.join("go"), "the start gate");
    }

    fn child_exit(code: i32) -> ! {
        // Flush the harness's captured streams
        // is unnecessary: child bodies report
        // through files and exit codes.
        std::process::exit(code);
    }

    /// Amendment 6, mechanism layer: two
    /// processes updating disjoint slices of
    /// the same file both survive — the lost
    /// update of the old wholesale writer is
    /// impossible under the transaction.
    #[test]
    fn two_processes_disjoint_updates_both_survive() {
        const TEST: &str = "two_processes_disjoint_updates_both_survive";
        if let Some((role, dir)) = child_spec(TEST) {
            let target = dir.join("state.toml");
            let key = if role == "a" { "alpha" } else { "beta" };
            wait_for_gate(&dir);
            for i in 1..=15 {
                transact(&target, &TransactOpts::new(Duration::from_secs(30)), |cur| {
                    Ok::<_, String>(Some(set_line(cur.unwrap(), key, &i.to_string())))
                })
                .unwrap_or_else(|e| {
                    eprintln!("child {role} transaction {i} failed: {e:?}");
                    child_exit(3);
                });
            }
            child_exit(0);
        }
        let dir = TestDir::new("disjoint");
        let target = dir.target("state.toml");
        std::fs::write(&target, "alpha = 0\nbeta = 0\n").unwrap();
        let a = spawn_child(TEST, "a", &dir.0);
        let b = spawn_child(TEST, "b", &dir.0);
        std::fs::write(dir.0.join("go"), "").unwrap();
        assert_child_ok(&wait_child(a, "disjoint writer a"), "disjoint writer a");
        assert_child_ok(&wait_child(b, "disjoint writer b"), "disjoint writer b");
        let final_text = std::fs::read_to_string(&target).unwrap();
        assert_eq!(line_value(&final_text, "alpha").as_deref(), Some("15"));
        assert_eq!(line_value(&final_text, "beta").as_deref(), Some("15"));
    }

    /// Amendment 6, mechanism layer: exclusion,
    /// proven by construction. Writer A is
    /// *inside* its transaction (its transform
    /// has run and is holding) when writer B
    /// attempts one: B must be refused with
    /// `LockContended`, and B's refusal is
    /// observed before A is released — so the
    /// proof does not rest on a race.
    #[test]
    fn rendezvous_proves_exclusion() {
        const TEST: &str = "rendezvous_proves_exclusion";
        if let Some((role, dir)) = child_spec(TEST) {
            let target = dir.join("state.toml");
            match role.as_str() {
                "holder" => {
                    let inside = dir.join("a-inside");
                    let release = dir.join("release-a");
                    let outcome = transact(
                        &target,
                        &TransactOpts::new(Duration::from_secs(30)),
                        |cur| {
                            // Inside the lock: announce,
                            // then hold until released.
                            std::fs::write(&inside, "").unwrap();
                            wait_for_file(&release, "the holder's release");
                            Ok::<_, String>(Some(set_line(cur.unwrap(), "alpha", "A")))
                        },
                    );
                    match outcome {
                        Ok(TransactOutcome::Written) => child_exit(0),
                        other => {
                            eprintln!("holder failed: {other:?}");
                            child_exit(3);
                        }
                    }
                }
                "contender" => {
                    let result = transact(
                        &target,
                        &TransactOpts::new(Duration::from_millis(300)),
                        |cur| Ok::<_, String>(Some(set_line(cur.unwrap(), "beta", "B"))),
                    );
                    match result {
                        Err(PersistError::LockContended) => {
                            std::fs::write(dir.join("b-result"), "contended").unwrap();
                            child_exit(0);
                        }
                        other => {
                            std::fs::write(dir.join("b-result"), format!("{other:?}"))
                                .unwrap();
                            child_exit(4);
                        }
                    }
                }
                _ => child_exit(2),
            }
        }
        let dir = TestDir::new("exclusion");
        let target = dir.target("state.toml");
        std::fs::write(&target, "alpha = 0\nbeta = 0\n").unwrap();
        let holder = spawn_child(TEST, "holder", &dir.0);
        // A is provably inside its transaction
        // (the marker is written by its
        // transform, which runs inside the lock).
        wait_for_file(&dir.0.join("a-inside"), "writer A entering its transaction");
        let contender = spawn_child(TEST, "contender", &dir.0);
        assert_child_ok(&wait_child(contender, "contender"), "contender");
        assert_eq!(
            std::fs::read_to_string(dir.0.join("b-result")).unwrap(),
            "contended"
        );
        // B wrote nothing, and A has not
        // committed yet: the target is still
        // the original bytes.
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "alpha = 0\nbeta = 0\n"
        );
        std::fs::write(dir.0.join("release-a"), "").unwrap();
        assert_child_ok(&wait_child(holder, "holder"), "holder");
        // Now B's update goes through, and both
        // writers' updates are present.
        let outcome = transact(&target, &opts(), |cur| {
            Ok::<_, String>(Some(set_line(cur.unwrap(), "beta", "B")))
        })
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Written);
        let final_text = std::fs::read_to_string(&target).unwrap();
        assert_eq!(line_value(&final_text, "alpha").as_deref(), Some("A"));
        assert_eq!(line_value(&final_text, "beta").as_deref(), Some("B"));
    }

    /// The verification window is inside the
    /// exclusion window (A6e-E1 follow-up): a
    /// writer whose commit has landed but whose
    /// verification is still running holds the
    /// lock, so a contender transaction is
    /// refused with `LockContended` — no
    /// intervening commit can slip between a
    /// commit and its verification. Proven by
    /// construction, like the exclusion test
    /// above: the checker's marker is written
    /// from inside the verification step, the
    /// contender's refusal is observed before
    /// the verifier is released, and the target
    /// already holds the verifier's bytes at
    /// that moment (the commit precedes
    /// verification; both precede the release).
    #[test]
    fn verification_window_excludes_a_contender() {
        const TEST: &str = "verification_window_excludes_a_contender";
        if let Some((role, dir)) = child_spec(TEST) {
            let target = dir.join("state.toml");
            match role.as_str() {
                "verifier" => {
                    let inside = dir.join("in-verify");
                    let release = dir.join("release-verify");
                    let outcome = transact_verified(
                        &target,
                        &TransactOpts::new(Duration::from_secs(30)),
                        |cur| Ok::<_, String>(Some(set_line(cur.unwrap(), "alpha", "V"))),
                        |committed| {
                            assert_eq!(committed, "alpha = V\nbeta = 0\n");
                            // Inside the verification
                            // step: announce, then
                            // hold until released.
                            std::fs::write(&inside, "").unwrap();
                            wait_for_file(&release, "the verifier's release");
                            true
                        },
                    );
                    match outcome {
                        Ok(VerifiedOutcome::Verified) => child_exit(0),
                        other => {
                            eprintln!("verifier failed: {other:?}");
                            child_exit(3);
                        }
                    }
                }
                "contender" => {
                    let result = transact(
                        &target,
                        &TransactOpts::new(Duration::from_millis(300)),
                        |cur| Ok::<_, String>(Some(set_line(cur.unwrap(), "beta", "B"))),
                    );
                    match result {
                        Err(PersistError::LockContended) => {
                            std::fs::write(dir.join("b-result"), "contended").unwrap();
                            child_exit(0);
                        }
                        other => {
                            std::fs::write(dir.join("b-result"), format!("{other:?}")).unwrap();
                            child_exit(4);
                        }
                    }
                }
                _ => child_exit(2),
            }
        }
        let dir = TestDir::new("verify-exclusion");
        let target = dir.target("state.toml");
        std::fs::write(&target, "alpha = 0\nbeta = 0\n").unwrap();
        let verifier = spawn_child(TEST, "verifier", &dir.0);
        // The verifier is provably inside its
        // verification step (the marker is
        // written by the checker, which runs
        // after the commit, inside the lock).
        wait_for_file(
            &dir.0.join("in-verify"),
            "the verifier entering verification",
        );
        // Its commit has already landed.
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "alpha = V\nbeta = 0\n"
        );
        let contender = spawn_child(TEST, "contender", &dir.0);
        assert_child_ok(&wait_child(contender, "contender"), "contender");
        assert_eq!(
            std::fs::read_to_string(dir.0.join("b-result")).unwrap(),
            "contended"
        );
        // The contender wrote nothing.
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "alpha = V\nbeta = 0\n"
        );
        std::fs::write(dir.0.join("release-verify"), "").unwrap();
        assert_child_ok(&wait_child(verifier, "verifier"), "verifier");
        // After the release, the contender's
        // update goes through normally.
        let outcome = transact(&target, &opts(), |cur| {
            Ok::<_, String>(Some(set_line(cur.unwrap(), "beta", "B")))
        })
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Written);
        let final_text = std::fs::read_to_string(&target).unwrap();
        assert_eq!(line_value(&final_text, "alpha").as_deref(), Some("V"));
        assert_eq!(line_value(&final_text, "beta").as_deref(), Some("B"));
    }

    /// Same-field contention: two processes
    /// writing the *same* key — the final file
    /// holds exactly one writer's value
    /// (last-writer-wins), never a mixture and
    /// never torn, and each writer's disjoint
    /// key survives intact.
    #[test]
    fn same_field_contention_last_writer_wins_never_torn() {
        const TEST: &str = "same_field_contention_last_writer_wins_never_torn";
        if let Some((role, dir)) = child_spec(TEST) {
            let target = dir.join("state.toml");
            wait_for_gate(&dir);
            for i in 1..=12 {
                let role_now = role.clone();
                transact(&target, &TransactOpts::new(Duration::from_secs(30)), |cur| {
                    let text = set_line(cur.unwrap(), "shared", &role_now);
                    Ok::<_, String>(Some(set_line(&text, &role_now, &i.to_string())))
                })
                .unwrap_or_else(|e| {
                    eprintln!("child {role} transaction {i} failed: {e:?}");
                    child_exit(3);
                });
            }
            child_exit(0);
        }
        let dir = TestDir::new("samefield");
        let target = dir.target("state.toml");
        std::fs::write(&target, "shared = none\na = 0\nb = 0\n").unwrap();
        let a = spawn_child(TEST, "a", &dir.0);
        let b = spawn_child(TEST, "b", &dir.0);
        std::fs::write(dir.0.join("go"), "").unwrap();
        assert_child_ok(&wait_child(a, "same-field writer a"), "same-field writer a");
        assert_child_ok(&wait_child(b, "same-field writer b"), "same-field writer b");
        let final_text = std::fs::read_to_string(&target).unwrap();
        let shared = line_value(&final_text, "shared").unwrap();
        assert!(shared == "a" || shared == "b", "shared holds one writer's value, got {shared}");
        assert_eq!(final_text.matches("shared = ").count(), 1, "exactly one shared line");
        assert_eq!(line_value(&final_text, "a").as_deref(), Some("12"));
        assert_eq!(line_value(&final_text, "b").as_deref(), Some("12"));
    }

    /// A lock holder killed mid-transaction:
    /// the OS releases the lock with the dead
    /// process's handle, so the next transaction
    /// proceeds with no manual cleanup, and the
    /// target still holds the pre-transaction
    /// bytes (the killed writer never reached
    /// its replace).
    #[test]
    fn killed_holder_lock_reacquired_target_intact() {
        const TEST: &str = "killed_holder_lock_reacquired_target_intact";
        if let Some((_role, dir)) = child_spec(TEST) {
            let target = dir.join("state.toml");
            let inside = dir.join("doomed-inside");
            let _ = transact::<String>(&target, &TransactOpts::new(Duration::from_secs(30)), |_cur| {
                std::fs::write(&inside, "").unwrap();
                // Hold the lock forever; the
                // parent kills this process.
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                }
            });
            child_exit(0);
        }
        let dir = TestDir::new("killed");
        let target = dir.target("state.toml");
        std::fs::write(&target, "alpha = 0\n").unwrap();
        let mut doomed = spawn_child(TEST, "doomed", &dir.0);
        wait_for_file(&dir.0.join("doomed-inside"), "the doomed holder entering");
        doomed.kill().unwrap();
        let _ = doomed.wait();
        // The killed writer never committed.
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "alpha = 0\n");
        // And the lock is already free.
        let outcome = transact(&target, &opts(), |cur| {
            Ok::<_, String>(Some(set_line(cur.unwrap(), "alpha", "1")))
        })
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Written);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "alpha = 1\n");
    }

    /// Interrupted replace: a writer that died
    /// after writing its temp file but before
    /// the rename leaves the target
    /// byte-identical, and the next transaction
    /// sweeps the orphan temp.
    #[test]
    fn interrupted_replace_orphan_is_swept() {
        const TEST: &str = "interrupted_replace_orphan_is_swept";
        if let Some((_role, dir)) = child_spec(TEST) {
            // Simulate the crashed writer's
            // residue: a temp file named exactly
            // as the mechanism names it (built
            // through the same helper, with this
            // process's pid), then die abruptly.
            let target = dir.join("state.toml");
            let temp = temp_path_for(&target, &dir);
            std::fs::write(&temp, "torn garbage").unwrap();
            child_exit(1);
        }
        let dir = TestDir::new("interrupted");
        let target = dir.target("state.toml");
        std::fs::write(&target, "alpha = 0\n").unwrap();
        let crasher = spawn_child(TEST, "crasher", &dir.0);
        let output = wait_child(crasher, "crasher");
        assert_eq!(output.status.code(), Some(1), "the crasher died as directed");
        // The orphan is present before the next
        // transaction, and the target is intact.
        assert_eq!(residue(&dir, "state.toml").len(), 1);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "alpha = 0\n");
        let outcome = transact(&target, &opts(), |cur| {
            Ok::<_, String>(Some(set_line(cur.unwrap(), "alpha", "1")))
        })
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Written);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "alpha = 1\n");
        assert_eq!(residue(&dir, "state.toml"), Vec::<String>::new());
    }

    /// Windows only (A6c-2): renaming over a file
    /// held open without delete sharing fails, so
    /// the replace takes its bounded retry path
    /// and the transaction surfaces `PreCommit`
    /// with the target untouched and no temp
    /// residue; once the handle closes, the same
    /// transaction succeeds. This is the one
    /// mechanism branch the Linux suite cannot
    /// exercise — Unix rename replaces over open
    /// files freely.
    #[cfg(windows)]
    #[test]
    fn rename_over_an_open_target_retries_then_refuses() {
        use std::os::windows::fs::OpenOptionsExt as _;

        // FILE_SHARE_READ: share for reading
        // only — delete sharing is not granted,
        // so a rename over the held file is
        // refused for as long as we hold it.
        const FILE_SHARE_READ: u32 = 0x0000_0001;

        let dir = TestDir::new("win-rename-open");
        let target = dir.target("state.toml");
        std::fs::write(&target, "alpha = 0\n").unwrap();
        let holder = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&target)
            .unwrap();
        let err = transact(&target, &opts(), |cur| {
            Ok::<_, String>(Some(set_line(cur.unwrap(), "alpha", "1")))
        })
        .unwrap_err();
        assert!(
            matches!(err, PersistError::PreCommit(_)),
            "expected the rename refusal as PreCommit, got {err:?}"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "alpha = 0\n");
        assert_eq!(residue(&dir, "state.toml"), Vec::<String>::new());
        drop(holder);
        let outcome = transact(&target, &opts(), |cur| {
            Ok::<_, String>(Some(set_line(cur.unwrap(), "alpha", "1")))
        })
        .unwrap();
        assert_eq!(outcome, TransactOutcome::Written);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "alpha = 1\n");
    }

    /// The sidecar's name is the target's name
    /// plus `.lock`, beside the target — the
    /// stable identity the whole design rests
    /// on.
    #[test]
    fn lock_sidecar_name_is_target_plus_lock() {
        let dir = Path::new("some").join("dir");
        assert_eq!(
            lock_path_for(&dir.join("state.toml")),
            dir.join("state.toml.lock")
        );
    }
}

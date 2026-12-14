//! The shared `state.toml` file machinery: the one
//! locked transaction implementation both state
//! owners write through (A7b; moved into gev-ai
//! at A7d, generalized over the owner's contents).
//!
//! The file has two logical owners — the AI state
//! ([`crate::aistate`]: `ai_provider`, `ai_models`,
//! `ai_providers`, `ai_blocked`), which lives in
//! this crate, and the viewer's state (in the host
//! crate: `preset`, `compact`, `comments`) — but
//! one file, one lock, one corruption-recovery
//! rule and one canonical render discipline, all
//! living here. Each owner contributes only its
//! own contents type (implementing
//! [`StateContents`]: its own tolerant parse of
//! its own keys, its own render) and its own op
//! type (implementing [`OpApply`]); neither owner
//! can name the other's keys in an op, and neither
//! forks a second transaction implementation. The
//! machinery is the A6c-2 adopter of
//! [`crate::persist`]: a write is a locked
//! transaction that re-reads the file inside the
//! lock and applies only the caller's field-level
//! changes to the fresh contents, then replaces
//! the file atomically. Malformed contents are
//! backed up and rewritten from empty — the
//! backup must succeed first, and the recovery is
//! disclosed through the commit (D-A6c-1). Unknown
//! keys — the other owner's included — are
//! carried through every rewrite.

use std::io;
use std::path::{Path, PathBuf};

use crate::persist::{self, PersistError, TransactOpts, TransactOutcome};

/// One owner's typed view of the state file's
/// contents: the tolerant per-field parse of the
/// keys that owner owns, and the canonical render
/// of a whole file from that owner's view (its own
/// keys typed, every other key carried through as
/// a preserved unknown — see [`ParsedFile`]).
pub trait StateContents: Default {
    /// The top-level keys this owner owns: every
    /// other top-level key in the file is a
    /// preserved unknown to this owner.
    const KNOWN_KEYS: &'static [&'static str];

    /// The typed contents of a parsed state
    /// document: the per-field tolerant read of
    /// this owner's keys (a field that is missing
    /// or wrong-typed is ignored while its valid
    /// siblings still apply).
    fn parse_doc(doc: &toml::Value) -> Self;

    /// Render the whole file from this owner's
    /// view: the contents' own keys in their
    /// canonical positions, the preserved unknowns
    /// carried through (see [`ParsedFile`]).
    fn render(&self, file: &ParsedFile<Self>) -> String;
}

/// One field-level change to the state file, as
/// the shared transaction applies it: an op of
/// either owner, applied to the freshly re-read
/// contents of that owner's type. Each owner's op
/// type implements this for its own keys only —
/// that disjointness is the ownership split (A7b).
pub trait OpApply<S> {
    fn apply(&self, state: &mut S);
}

/// What a committed state transaction did: the
/// outcome, the contents the file now holds (the
/// fresh contents with the ops applied, in the
/// caller's owner's view), and the recovery facts
/// the caller must disclose. Callers folding this
/// back into a "known" state must adopt only the
/// fields their ops named, at the ops'
/// granularity (A7f.1): `state` also carries
/// whatever other processes landed in the
/// meantime, and adopting it wholesale would
/// manufacture diffs the caller never authored —
/// "known" is a per-field reconciliation basis,
/// not this snapshot.
#[derive(Debug)]
pub struct StateCommit<S> {
    pub outcome: TransactOutcome,
    pub state: S,
    /// Malformed contents were found and backed up
    /// to this path before the rewrite proceeded
    /// from empty state (D-A6c-1). The caller
    /// discloses the recovery.
    pub backup: Option<PathBuf>,
    /// The replace committed — the state above
    /// **is** the file — but the post-commit
    /// durability step failed, so the write counts
    /// as persisted with its durability
    /// unconfirmed (never as uncommitted).
    pub durability_uncertain: bool,
}

/// A state transaction failure. Malformed
/// *content* is not here: it is recovered inside
/// the transaction (backup-and-proceed) and
/// reported through [`StateCommit::backup`].
#[derive(Debug)]
pub enum StateError {
    /// The sidecar lock file could not be opened
    /// or created. Nothing was written.
    LockUnavailable(io::Error),
    /// Another process held the lock past the
    /// deadline. Nothing was written; the
    /// retryable failure class.
    LockContended,
    /// The file could not be re-read inside the
    /// lock (permissions, I/O). Distinct from
    /// malformed content: an unreadable file is
    /// never backed up or replaced.
    ReadFailed(io::Error),
    /// The contents were malformed but the backup
    /// write failed, so the transaction refused:
    /// the original file is untouched (D-A6c-1:
    /// the backup must succeed before
    /// replacement).
    BackupFailed(io::Error),
    /// A failure before the atomic replace
    /// committed. The file is untouched.
    PreCommit(io::Error),
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StateError::LockUnavailable(e) => {
                write!(f, "the state lock file could not be opened: {e}")
            }
            StateError::LockContended => {
                write!(f, "another gev process is updating the state file")
            }
            StateError::ReadFailed(e) => write!(f, "the state file could not be read: {e}"),
            StateError::BackupFailed(e) => {
                write!(f, "the corrupt state file could not be backed up: {e}")
            }
            StateError::PreCommit(e) => {
                write!(f, "the state update failed before it was committed: {e}")
            }
        }
    }
}

impl std::error::Error for StateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StateError::LockUnavailable(e)
            | StateError::ReadFailed(e)
            | StateError::BackupFailed(e)
            | StateError::PreCommit(e) => Some(e),
            StateError::LockContended => None,
        }
    }
}

/// The transform's private abort channel: the
/// failed backup (the mechanism's own refusal)
/// plus, for a computed transaction, the
/// caller's refusal — kept as two variants so
/// the caller's reason is never mistaken for a
/// mechanism failure.
#[derive(Debug)]
enum StateAbort<E> {
    BackupFailed(io::Error),
    Caller(E),
}

/// Why a computed state transaction
/// ([`transact`]) did not commit: the caller's
/// own refusal, kept distinct from a failure of
/// the state mechanism itself.
#[derive(Debug)]
pub enum StateTxError<E> {
    /// The caller's computation refused the
    /// fresh state (a validation verdict, a
    /// missing target). Nothing was written.
    Aborted(E),
    /// The state mechanism failed (lock, read,
    /// backup, pre-commit). Nothing was written,
    /// or — for a caller's refusal discovered
    /// only after the fact — see the operation's
    /// own outcome types.
    Failed(StateError),
}

/// A parsed state file, in one owner's view: the
/// owner's typed contents (through its tolerant
/// per-field parse) plus the top-level keys this
/// owner does not know, carried through a rewrite
/// so the other owner's fields — and a newer
/// build's fields — survive this owner's writes
/// (amendment 4). Unknown keys are split by
/// shape: scalars render inside the scalar
/// block, tables and arrays of tables render
/// after the known tables. Two limitations,
/// stated plainly: unknown keys *nested inside*
/// the known tables (`[ai_models]`,
/// `[[ai_providers]]` entries) are not carried
/// by this split (the tolerant parse owns those
/// tables — the `[[ai_providers]]` entries carry
/// their own unknowns, see
/// [`crate::aistate::AddedProvider`]), and
/// preserved unknowns are re-rendered in this
/// writer's canonical position and formatting,
/// not their original one.
pub struct ParsedFile<S> {
    pub state: S,
    pub unknown_scalars: Vec<(String, toml::Value)>,
    pub unknown_tables: Vec<(String, toml::Value)>,
}

impl<S: Default> Default for ParsedFile<S> {
    fn default() -> Self {
        ParsedFile {
            state: S::default(),
            unknown_scalars: Vec::new(),
            unknown_tables: Vec::new(),
        }
    }
}

impl<S> ParsedFile<S> {
    /// The preserved scalar value for `key`, if
    /// the file carries one this owner does not
    /// own.
    pub fn unknown_scalar(&self, key: &str) -> Option<&toml::Value> {
        self.unknown_scalars
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    /// The preserved table-class value for `key`,
    /// if the file carries one this owner does not
    /// own.
    pub fn unknown_table(&self, key: &str) -> Option<&toml::Value> {
        self.unknown_tables
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    /// The preserved scalar entries other than
    /// `except` (the keys a render has already
    /// placed in their canonical positions).
    pub fn unknown_scalars_except(&self, except: &[&str]) -> Vec<(String, toml::Value)> {
        self.unknown_scalars
            .iter()
            .filter(|(name, _)| !except.contains(&name.as_str()))
            .cloned()
            .collect()
    }

    /// The preserved table-class entries other
    /// than `except`, in file order.
    pub fn unknown_tables_except(&self, except: &[&str]) -> Vec<(String, toml::Value)> {
        self.unknown_tables
            .iter()
            .filter(|(name, _)| !except.contains(&name.as_str()))
            .cloned()
            .collect()
    }
}

/// The canonical scalar order of the state file:
/// the viewer triple, then the AI pick. A render
/// places its own typed scalars and the other
/// owner's preserved scalars in this order, so a
/// rewrite by either owner keeps the file's head
/// in the same shape (the historical writer's
/// order, unchanged).
pub const SCALAR_ORDER: [&str; 6] = [
    "preset",
    "compact",
    "comments",
    "ai_provider",
    "profile_cli",
    "profile_editor",
];

/// Parse state text for a transaction, in the
/// view of the owner whose contents type is `S`.
/// `Err` means the text is not a TOML document at
/// all — the malformed-content case (the per-field
/// tolerance lives one level down, in the typed
/// parse, and never fails).
pub(crate) fn parse_file<S: StateContents>(text: &str) -> Result<ParsedFile<S>, ()> {
    let value: toml::Value = toml::from_str(text).map_err(|_| ())?;
    let mut file = ParsedFile {
        state: S::parse_doc(&value),
        ..ParsedFile::default()
    };
    if let Some(table) = value.as_table() {
        for (key, val) in table {
            if S::KNOWN_KEYS.contains(&key.as_str()) {
                continue;
            }
            if is_table_class(val) {
                file.unknown_tables.push((key.clone(), val.clone()));
            } else {
                file.unknown_scalars.push((key.clone(), val.clone()));
            }
        }
    }
    Ok(file)
}

pub fn is_table_class(value: &toml::Value) -> bool {
    match value {
        toml::Value::Table(_) => true,
        toml::Value::Array(items) => !items.is_empty() && items.iter().all(|item| item.is_table()),
        _ => false,
    }
}

/// Serialize a fragment of preserved unknown
/// keys (a one-off table holding just them).
/// A value that came out of a parsed document
/// always serializes; the empty fallback exists
/// only so a pathological value degrades to
/// dropping the unknowns rather than failing
/// the whole write.
pub fn render_fragment(entries: &[(String, toml::Value)]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut map = toml::map::Map::new();
    for (key, value) in entries {
        map.insert(key.clone(), value.clone());
    }
    toml::to_string(&toml::Value::Table(map)).unwrap_or_default()
}

/// Serialize one preserved key on its own (the
/// fragment form a render uses to place a single
/// carried key in its canonical position).
pub fn render_entry(key: &str, value: &toml::Value) -> String {
    render_fragment(&[(key.to_string(), value.clone())])
}

/// Write a byte-exact backup of a malformed
/// state file beside it: `state.toml.bak`, then
/// `state.toml.bak-1`, `-2`, … — the first name
/// that does not exist, so an earlier incident's
/// backup is never overwritten. The sequence is
/// bounded at ten generations: far beyond any
/// plausible run of corruption incidents, and
/// the bound makes "every candidate blocked" a
/// reachable refusal rather than an infinite
/// search. The write is create-only and synced
/// (the mechanism's [`persist::create_new_file`]);
/// any I/O error fails the backup, and with it
/// the transaction.
fn write_backup(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let mut base_name = path.as_os_str().to_owned();
    base_name.push(".bak");
    let base = PathBuf::from(base_name);
    for i in 0..10 {
        let candidate = if i == 0 {
            base.clone()
        } else {
            let mut name = base.as_os_str().to_owned();
            name.push(format!("-{i}"));
            PathBuf::from(name)
        };
        match persist::create_new_file(&candidate, bytes) {
            Ok(true) => return Ok(candidate),
            Ok(false) => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many state file backups",
    ))
}

/// Run one state transaction with a fixed op
/// list: apply `ops`, in order, to the state
/// file at `path` through the safe persistence
/// mechanism. The file is re-read inside the
/// lock; the ops apply to *that* state; the
/// result is rendered over the fresh contents
/// (unknown fields preserved — see
/// [`ParsedFile`]). When the rendered bytes
/// equal the current bytes the transaction is
/// [`TransactOutcome::Unchanged`] and no
/// replacement or fsync happens.
///
/// Malformed contents (not UTF-8, or not a
/// TOML document) are recovered, D-A6c-1: the
/// original bytes are backed up beside the
/// file (see [`write_backup`]) and the ops
/// apply to the empty state; the backup path
/// rides back in [`StateCommit::backup`] for
/// the caller to disclose. If the backup
/// cannot be written the transaction refuses
/// with [`StateError::BackupFailed`] and the
/// original is untouched. An *unreadable* file
/// (a read error inside the lock) is a
/// different fact: [`StateError::ReadFailed`],
/// no backup, no replacement.
pub fn transact_ops<S, O>(
    path: &Path,
    opts: &TransactOpts,
    ops: &[O],
) -> Result<StateCommit<S>, StateError>
where
    S: StateContents,
    O: OpApply<S> + Clone,
{
    let ops = ops.to_vec();
    let compute = move |_: &S| -> Result<(Vec<O>, ()), std::convert::Infallible> {
        Ok((ops, ()))
    };
    match transact(path, opts, compute) {
        Ok((commit, ())) => Ok(commit),
        Err(StateTxError::Failed(e)) => Err(e),
        Err(StateTxError::Aborted(never)) => match never {},
    }
}

/// Run one state transaction whose ops are
/// *computed from the freshly re-read state,
/// inside the lock* (A6f-2): the computation
/// receives the fresh contents — the same
/// contents the returned ops then apply
/// to — so a caller can validate against the
/// state as it stands at the decision point
/// (the provider-management layer's
/// validation-inside-the-transaction rule) and
/// refuse with its own typed reason, which
/// rides back as [`StateTxError::Aborted`]
/// with nothing written. Everything else —
/// malformed-content recovery, unknown-key
/// preservation, the committed-with-uncertain-
/// durability rule — is [`transact_ops`]'s
/// machinery, shared: this is the same
/// transaction with a computed delta, not a
/// second writer. The computation also returns
/// a value (facts gathered from the fresh
/// state), which rides back beside the commit.
pub fn transact<S, O, T, E>(
    path: &Path,
    opts: &TransactOpts,
    compute: impl FnOnce(&S) -> Result<(Vec<O>, T), E>,
) -> Result<(StateCommit<S>, T), StateTxError<E>>
where
    S: StateContents,
    O: OpApply<S>,
{
    #[cfg(any(test, feature = "test-support"))]
    TRANSACT_COUNT.with(|count| count.set(count.get() + 1));
    let mut produced: Option<(S, Option<PathBuf>)> = None;
    let mut computed: Option<T> = None;
    let result = persist::transact_bytes(path, opts, |current| {
        let (mut file, mut backup) = match current {
            None => (ParsedFile::default(), None),
            Some(bytes) => {
                let parsed = std::str::from_utf8(bytes)
                    .map_err(|_| ())
                    .and_then(|text| parse_file::<S>(text));
                match parsed {
                    Ok(file) => (file, None),
                    Err(()) => {
                        // Malformed content:
                        // backup-and-proceed.
                        let backup_path =
                            write_backup(path, bytes).map_err(StateAbort::BackupFailed)?;
                        (ParsedFile::default(), Some(backup_path))
                    }
                }
            }
        };
        let (ops, value) = compute(&file.state).map_err(StateAbort::Caller)?;
        computed = Some(value);
        let mut state = std::mem::take(&mut file.state);
        for op in &ops {
            op.apply(&mut state);
        }
        let text = state.render(&file);
        produced = Some((state, backup.take()));
        if current.is_some_and(|bytes| bytes == text.as_bytes()) {
            Ok(None)
        } else {
            Ok(Some(text.into_bytes()))
        }
    });
    let mut committed = |outcome: TransactOutcome, durability_uncertain: bool| {
        let (state, backup) = produced.take().unwrap_or_default();
        StateCommit {
            outcome,
            state,
            backup,
            durability_uncertain,
        }
    };
    match result {
        Ok(outcome) => Ok((
            committed(outcome, false),
            computed.expect("a committed transaction ran its computation"),
        )),
        // The replace committed; only the
        // durability confirmation failed. The
        // produced state IS the file: report it
        // as committed, flagged (amendment 5).
        Err(PersistError::PostCommitDurability(_)) => Ok((
            committed(TransactOutcome::Written, true),
            computed.expect("a committed transaction ran its computation"),
        )),
        Err(PersistError::Aborted(StateAbort::BackupFailed(e))) => {
            Err(StateTxError::Failed(StateError::BackupFailed(e)))
        }
        Err(PersistError::Aborted(StateAbort::Caller(e))) => Err(StateTxError::Aborted(e)),
        Err(PersistError::LockUnavailable(e)) => {
            Err(StateTxError::Failed(StateError::LockUnavailable(e)))
        }
        Err(PersistError::LockContended) => {
            Err(StateTxError::Failed(StateError::LockContended))
        }
        Err(PersistError::ReadFailed(e)) => {
            Err(StateTxError::Failed(StateError::ReadFailed(e)))
        }
        Err(PersistError::PreCommit(e)) => {
            Err(StateTxError::Failed(StateError::PreCommit(e)))
        }
        Err(PersistError::MalformedContent) => {
            unreachable!("the byte form imposes no UTF-8 condition")
        }
    }
}

// Test-only count of state transactions on
// this thread (the per-action transaction
// measurement in the host's app tests). Thread-local
// so parallel tests never inflate each other.
// It lives with the shared machinery both owners
// write through, so it counts every owner's
// transactions; test builds reach it through the
// `test-support` feature, the gevcard pattern —
// a release build carries neither the counter
// nor the increment.
#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static TRANSACT_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(any(test, feature = "test-support"))]
pub fn transact_count() -> u64 {
    TRANSACT_COUNT.with(|count| count.get())
}

/// Escape a string as a TOML basic string (the subset
/// the state writer emits).
pub fn basic_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

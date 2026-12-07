//! The shared `state.toml` file machinery: the one
//! locked transaction implementation both state
//! owners write through (A7b).
//!
//! The file has two logical owners — the viewer's
//! state ([`crate::state`]: `preset`, `compact`,
//! `comments`) and the AI state ([`crate::aistate`]:
//! `ai_provider`, `ai_models`, `ai_providers`,
//! `ai_blocked`) — but one file, one lock, one
//! corruption-recovery rule and one canonical
//! render, all living here. Each owner's module
//! contributes only its own op type (implementing
//! [`OpApply`]) and its own typed view of the
//! contents; neither owner can name the other's
//! keys in an op, and neither forks a second
//! transaction implementation. The machinery is
//! the A6c-2 adopter of `crate::ai_engine::persist`:
//! a write is a locked transaction that re-reads
//! the file inside the lock and applies only the
//! caller's field-level changes to the fresh
//! contents, then replaces the file atomically.
//! Malformed contents are backed up and rewritten
//! from empty — the backup must succeed first, and
//! the recovery is disclosed through the commit
//! (D-A6c-1). Unknown keys — the other owner's
//! included — are carried through every rewrite.

use std::io;
use std::path::{Path, PathBuf};

use crate::ai_engine::client::AuthMethod;
use crate::ai_engine::persist::{self, PersistError, TransactOpts, TransactOutcome};
use crate::state::PersistedState;

/// One field-level change to the state file, as
/// the shared transaction applies it: an op of
/// either owner, applied to the freshly re-read
/// contents. Each owner's op type implements this
/// for its own keys only — that disjointness is
/// the ownership split (A7b).
pub(crate) trait OpApply {
    fn apply(&self, state: &mut PersistedState);
}

/// What a committed state transaction did: the
/// outcome, the state the file now holds (the
/// fresh contents with the ops applied — the
/// caller's accurate "known" state), and the
/// recovery facts the caller must disclose.
#[derive(Debug)]
pub struct StateCommit {
    pub outcome: TransactOutcome,
    pub state: PersistedState,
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

/// A parsed state file: the known state (through
/// the tolerant per-field parse) plus the
/// top-level keys this version does not know,
/// carried through a rewrite so a newer gev's
/// fields survive an older gev's writes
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
/// `crate::aistate::AddedProvider`), and
/// preserved unknowns are re-rendered in this
/// writer's canonical position and formatting,
/// not their original one.
#[derive(Default)]
pub(crate) struct ParsedFile {
    pub(crate) state: PersistedState,
    pub(crate) unknown_scalars: Vec<(String, toml::Value)>,
    pub(crate) unknown_tables: Vec<(String, toml::Value)>,
}

const KNOWN_KEYS: [&str; 7] = [
    "preset",
    "compact",
    "comments",
    "ai_provider",
    "ai_models",
    "ai_providers",
    "ai_blocked",
];

/// Parse state text for a transaction. `Err`
/// means the text is not a TOML document at all
/// — the malformed-content case (the per-field
/// tolerance lives one level down, in the typed
/// parse, and never fails).
pub(crate) fn parse_file(text: &str) -> Result<ParsedFile, ()> {
    let value: toml::Value = toml::from_str(text).map_err(|_| ())?;
    let mut file = ParsedFile {
        state: crate::state::parse_doc(&value),
        ..ParsedFile::default()
    };
    if let Some(table) = value.as_table() {
        for (key, val) in table {
            if KNOWN_KEYS.contains(&key.as_str()) {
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

/// Serialize one table-class unknown key of an
/// `[[ai_providers]]` entry as a fragment rooted at
/// a synthetic `ai_providers` table, so the
/// serializer emits the `[ai_providers.<key>]` (or
/// `[[ai_providers.<key>]]`) headers that attach the
/// value to the most recent entry. Like
/// [`render_fragment`], a pathological value
/// degrades to dropping this key rather than
/// failing the whole write.
fn render_entry_table_fragment(key: &str, value: &toml::Value) -> String {
    let mut entry_map = toml::map::Map::new();
    entry_map.insert(key.to_string(), value.clone());
    let mut root = toml::map::Map::new();
    root.insert(
        "ai_providers".to_string(),
        toml::Value::Table(entry_map),
    );
    toml::to_string(&toml::Value::Table(root)).unwrap_or_default()
}

pub(crate) fn is_table_class(value: &toml::Value) -> bool {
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
pub(crate) fn render_fragment(entries: &[(String, toml::Value)]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut map = toml::map::Map::new();
    for (key, value) in entries {
        map.insert(key.clone(), value.clone());
    }
    toml::to_string(&toml::Value::Table(map)).unwrap_or_default()
}

/// Render a state exactly as the historical
/// writer did: the fields the state states, in
/// the canonical order, with the AI slice's
/// sections after the scalars. For a fully
/// stated state the bytes are byte-identical to
/// the pre-A6c-2 writer's output for the same
/// logical state (the §9.2 equivalence the
/// tests pin). Fields the state does not state
/// are omitted — a transaction never invents
/// values for fields its ops did not touch.
pub(crate) fn render(state: &PersistedState, file: &ParsedFile) -> String {
    let mut text = String::new();
    if let Some(preset) = &state.preset {
        text.push_str(&format!("preset = {}\n", basic_string(preset)));
    }
    if let Some(compact) = state.compact {
        text.push_str(&format!("compact = {compact}\n"));
    }
    if let Some(comments) = state.comments {
        text.push_str(&format!("comments = {comments}\n"));
    }
    let ai = &state.ai;
    if let Some(provider) = &ai.provider {
        text.push_str(&format!("ai_provider = {}\n", basic_string(provider)));
    }
    text.push_str(&render_fragment(&file.unknown_scalars));
    if !ai.models.is_empty() {
        let mut models = ai.models.clone();
        models.sort();
        text.push_str("\n[ai_models]\n");
        for (name, model) in models {
            text.push_str(&format!(
                "{} = {}\n",
                basic_string(&name),
                basic_string(&model)
            ));
        }
    }
    for provider in &ai.providers {
        // The auth lines follow the append block's
        // rule (A6d): present only where the legacy
        // derivation from `api_key_env` would lose
        // them, so an ordinary env or keyless entry
        // keeps the exact bytes it has always had,
        // and a stored entry carries both lines.
        let mut auth_lines = String::new();
        if provider.auth != AuthMethod::derive(&provider.api_key_env) {
            auth_lines.push_str(&format!(
                "auth = {}\n",
                basic_string(provider.auth.as_str())
            ));
        }
        if !provider.credential.is_empty() {
            auth_lines.push_str(&format!(
                "credential = {}\n",
                basic_string(&provider.credential)
            ));
        }
        text.push_str(&format!(
            "\n[[ai_providers]]\nname = {}\nbase_url = {}\napi_key_env = {}\n{}model = {}\n",
            basic_string(&provider.name),
            basic_string(&provider.base_url),
            basic_string(&provider.api_key_env),
            auth_lines,
            basic_string(&provider.model),
        ));
        // The entry's preserved unknown keys (A6g
        // step 0), re-rendered semantically: values
        // that can stand on a `key = value` line go
        // inside the entry's block; table-class
        // values (tables, arrays of tables) go after
        // it as `[ai_providers.<key>]` fragments —
        // a dotted header there attaches to the
        // array's most recent element, which is
        // this entry, provided it is emitted before
        // the next `[[ai_providers]]` header (the
        // loop's order guarantees that). Formatting
        // is the serializer's, not the source's:
        // semantic preservation, not byte-exactness.
        // Two passes, not source order: every inline
        // value must precede the first table header,
        // or it would land inside that subtable.
        for (key, value) in &provider.unknown {
            if !is_table_class(value) {
                let entry = (key.clone(), value.clone());
                text.push_str(&render_fragment(std::slice::from_ref(&entry)));
            }
        }
        for (key, value) in &provider.unknown {
            if is_table_class(value) {
                text.push_str(&render_entry_table_fragment(key, value));
            }
        }
    }
    for blocked in &ai.blocked {
        text.push_str(&format!(
            "\n[[ai_blocked]]\nname = {}\nreason = {}\n",
            basic_string(&blocked.name),
            basic_string(&blocked.reason),
        ));
    }
    for entry in &file.unknown_tables {
        text.push('\n');
        text.push_str(&render_fragment(std::slice::from_ref(entry)));
    }
    text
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
pub(crate) fn transact_ops<O>(
    path: &Path,
    opts: &TransactOpts,
    ops: &[O],
) -> Result<StateCommit, StateError>
where
    O: OpApply + Clone,
{
    let ops = ops.to_vec();
    let compute = move |_: &PersistedState| -> Result<(Vec<O>, ()), std::convert::Infallible> {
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
/// receives the fresh [`PersistedState`] — the
/// same contents the returned ops then apply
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
pub(crate) fn transact<O, T, E>(
    path: &Path,
    opts: &TransactOpts,
    compute: impl FnOnce(&PersistedState) -> Result<(Vec<O>, T), E>,
) -> Result<(StateCommit, T), StateTxError<E>>
where
    O: OpApply,
{
    #[cfg(test)]
    TRANSACT_COUNT.with(|count| count.set(count.get() + 1));
    let mut produced: Option<(PersistedState, Option<PathBuf>)> = None;
    let mut computed: Option<T> = None;
    let result = persist::transact_bytes(path, opts, |current| {
        let (mut file, mut backup) = match current {
            None => (ParsedFile::default(), None),
            Some(bytes) => {
                let parsed = std::str::from_utf8(bytes)
                    .map_err(|_| ())
                    .and_then(|text| parse_file(text));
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
        let text = render(&state, &file);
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
// measurement in the app tests). Thread-local
// so parallel tests never inflate each other.
#[cfg(test)]
thread_local! {
    static TRANSACT_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn transact_count() -> u64 {
    TRANSACT_COUNT.with(|count| count.get())
}

/// Escape a string as a TOML basic string (the subset
/// the state writer emits).
pub(crate) fn basic_string(value: &str) -> String {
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

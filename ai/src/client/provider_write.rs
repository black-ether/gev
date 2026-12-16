use std::time::Duration;

use super::config::{AuthMethod, Provider};

/// The outcome of trying to persist a panel-added
/// provider into `ai.toml` — the two-verdict
/// compatibility surface the A6a append matrix
/// pins. Callers that must tell a gate refusal
/// (ineligibility) from a persistence failure use
/// [`try_append_provider_to_config`] and its
/// [`AppendAttempt`] instead; this surface folds
/// both into `FellBack`, exactly as it always has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AppendOutcome {
    /// The `[[providers]]` entry was appended to the
    /// file, existing content untouched.
    Appended,
    /// The append was not safe (or not possible); the
    /// caller keeps the provider in `state.toml`
    /// instead.
    FellBack,
}

/// Why the append gate did not produce a block:
/// the gate's two verdicts, carried back through
/// the persistence mechanism's refusal channel.
/// `pub(crate)` since A6f-2: the provider-
/// management layer composes its own gate
/// closure around this one (validation layered
/// over the unchanged verdicts), so the type
/// must be nameable outside this module.
/// Widened to `pub` in A7c, when the management
/// layer sat across the gev-ai crate boundary;
/// restored to `pub(crate)` in A7d, when the
/// management layer joined this crate and
/// crate visibility reaches it again. The type
/// itself is unchanged throughout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppendGate {
    /// The file is not eligible for appending:
    /// absent, unparseable, or carrying a table
    /// header that would capture the new entry.
    /// The caller's fallback decision (store the
    /// provider in `state.toml`) applies to this
    /// verdict only.
    Ineligible,
    /// The file already carries an entry with
    /// exactly this provider's fields (the four
    /// original fields plus its authentication
    /// shape): a previous attempt committed it
    /// (its durability confirmation may have been
    /// the only thing that failed). The append is
    /// complete at the operation level — nothing
    /// is written again.
    AlreadyPresent,
}

/// A persistence failure of a provider append:
/// the append was eligible (or never got to be
/// judged) but the write itself failed. This is
/// a different fact from [`AppendAttempt::Ineligible`]
/// and is never folded into the fallback
/// decision — the caller surfaces it as the
/// failure it is. Mirrors the state layer's
/// `StateError` split (A6c-2).
#[derive(Debug)]
pub enum AppendFailure {
    /// The sidecar lock file could not be opened
    /// or created. Nothing was written.
    LockUnavailable(std::io::Error),
    /// Another process held the lock past the
    /// strict deadline. Nothing was written; the
    /// retryable failure class.
    LockContended,
    /// The file could not be re-read inside the
    /// lock (permissions, I/O). Nothing was
    /// written. Distinct from ineligibility: an
    /// unreadable file is a failure, an absent
    /// or unparseable one is a verdict.
    ReadFailed(std::io::Error),
    /// A failure before the atomic replace
    /// committed (temp write, rename). The file
    /// is untouched.
    PreCommit(std::io::Error),
}

impl std::fmt::Display for AppendFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AppendFailure::LockUnavailable(e) => {
                write!(f, "the ai.toml lock file could not be opened: {e}")
            }
            AppendFailure::LockContended => {
                write!(f, "another gev process is updating ai.toml")
            }
            AppendFailure::ReadFailed(e) => {
                write!(f, "ai.toml could not be read: {e}")
            }
            AppendFailure::PreCommit(e) => {
                write!(f, "the append failed before it was committed: {e}")
            }
        }
    }
}

impl std::error::Error for AppendFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            AppendFailure::LockUnavailable(e)
            | AppendFailure::ReadFailed(e)
            | AppendFailure::PreCommit(e) => Some(e),
            AppendFailure::LockContended => None,
        }
    }
}

/// The detailed outcome of a provider append
/// attempt (A6c-3). The split that matters:
/// [`Ineligible`](AppendAttempt::Ineligible) is
/// the gate's verdict — the fallback decision
/// belongs to it — while
/// [`Failed`](AppendAttempt::Failed) is a
/// persistence failure, surfaced as a failure
/// and never silently converted into a fallback.
#[derive(Debug)]
pub enum AppendAttempt {
    /// The entry was committed after the original
    /// bytes. `durability_uncertain` marks the
    /// post-commit case (amendment 5): the
    /// replace committed — the entry **is** in
    /// the file — but the durability confirmation
    /// (the Unix directory fsync) failed, so the
    /// write counts as committed with its
    /// durability unconfirmed, never as
    /// uncommitted.
    Appended { durability_uncertain: bool },
    /// The entry was already in the file (see
    /// [`AppendGate::AlreadyPresent`]): a retry
    /// of an append whose commit landed resolves
    /// here instead of appending a duplicate or
    /// refusing at the gate.
    AlreadyCommitted,
    /// The gate refused: the file is not eligible
    /// for appending. Nothing was written.
    Ineligible,
    /// The write failed. Nothing was committed.
    Failed(AppendFailure),
}

/// Escape a string as a TOML basic string (the subset
/// the appended entry needs). Shared with the span
/// writer (A6f-3), which writes field lines under the
/// same discipline.
pub(crate) fn toml_basic_string(value: &str) -> String {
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

/// The block an append commits for `provider`:
/// one `[[providers]]` entry, in the form every
/// append has always written — the four original
/// fields in their order, with the A6d auth lines
/// present only where the legacy derivation would
/// lose them: an `auth` line appears when the
/// method differs from what `api_key_env` alone
/// derives (so an ordinary env or keyless entry
/// keeps its exact historical bytes), and a
/// `credential` line whenever a reference is
/// named. A `stored` entry therefore always
/// carries both lines.
pub(super) fn provider_block(provider: &Provider) -> String {
    let mut block = format!(
        "\n[[providers]]\nname = {}\nbase_url = {}\napi_key_env = {}\n",
        toml_basic_string(&provider.name),
        toml_basic_string(&provider.base_url),
        toml_basic_string(&provider.api_key_env),
    );
    if provider.auth != AuthMethod::derive(&provider.api_key_env) {
        block.push_str(&format!(
            "auth = {}\n",
            toml_basic_string(provider.auth.as_str())
        ));
    }
    if !provider.credential.is_empty() {
        block.push_str(&format!(
            "credential = {}\n",
            toml_basic_string(&provider.credential)
        ));
    }
    block.push_str(&format!("model = {}\n", toml_basic_string(&provider.model)));
    block
}

/// Whether the parsed file already carries a
/// `[[providers]]` entry that is exactly
/// `provider` — all four original fields AND the
/// authentication shape (A6d's equivalence audit):
/// the entry's effective method (its `auth` field
/// when present, else the legacy derivation from
/// its `api_key_env`) and its credential reference
/// must also match, so an entry equal on the four
/// fields but differing in auth is NOT this
/// provider — it appends (and is shadowed by the
/// first, the A6a matrix's duplicate-name pin).
/// Only the exact entry makes a re-attempt
/// resolve as already committed. An entry whose
/// `auth` value is unrecognized has no effective
/// method and never matches.
fn provider_entry_present(value: &toml::Value, provider: &Provider) -> bool {
    fn field<'a>(entry: &'a toml::Value, key: &str) -> &'a str {
        entry.get(key).and_then(|v| v.as_str()).unwrap_or("")
    }
    fn effective_auth(entry: &toml::Value) -> Option<AuthMethod> {
        let raw = field(entry, "auth");
        if raw.is_empty() {
            Some(AuthMethod::derive(field(entry, "api_key_env")))
        } else {
            AuthMethod::parse(raw)
        }
    }
    let Some(entries) = value.get("providers").and_then(|v| v.as_array()) else {
        return false;
    };
    entries.iter().any(|entry| {
        field(entry, "name") == provider.name
            && field(entry, "base_url") == provider.base_url
            && field(entry, "api_key_env") == provider.api_key_env
            && field(entry, "model") == provider.model
            && effective_auth(entry) == Some(provider.auth)
            && field(entry, "credential") == provider.credential
    })
}

/// Whether a line (already start-trimmed) is
/// exactly the `[gevcard]` table header, with an
/// optional trailing comment: the one header the
/// A6e-E3 extension admits (see `append_gate`).
/// The spelling is exact — `[ gevcard ]` is the
/// same table to TOML but not to this matcher,
/// and the scan's discipline is to refuse what
/// it cannot classify (the safe direction; the
/// policy writer only ever writes the exact
/// spelling). A `#` cannot appear inside a
/// bare-key header, so cutting the line at its
/// first `#` cannot misjudge a header line.
/// Shared with the gevcard policy writer
/// (`crate::gevcard::policy`), which locates the
/// table by the same spelling the gate admits.
pub(crate) fn is_gevcard_header_line(start_trimmed: &str) -> bool {
    let head = start_trimmed.split('#').next().unwrap_or("");
    head.trim_end() == "[gevcard]"
}

/// The append safety gate (the A6a group-4
/// matrix is its contract): the file must exist,
/// parse as TOML, and contain no table header
/// other than `[[providers]]` (a value written
/// under a trailing table header would silently
/// land in that table, not in the new entry; a
/// `[` at a line start inside a multi-line
/// string also trips this check, which simply
/// refuses — the safe direction).
///
/// **The A6e-E3 extension (narrow, and the only
/// one):** a `[gevcard]` header is also
/// admissible, but only in the file's leading
/// region — before the first `[[providers]]`
/// entry, the position the E3 template and the
/// gevcard policy writer both use. There it is a
/// sibling top-level table the appended block
/// cannot land inside (the block carries its own
/// `[[providers]]` header and lands at the end
/// of the file). A `[gevcard]` header after any
/// provider entry refuses exactly as before, as
/// do all other foreign tables, `[[gevcard]]`,
/// and every ambiguous shape; the gate gains no
/// other admissible header and is still not a
/// general TOML writer. The extension's cells
/// are pinned by the `a6e3_append_*` matrix.
///
/// One check sits ahead of the header scan: an
/// entry with exactly this provider's fields
/// already in the file makes the attempt
/// [`AppendGate::AlreadyPresent`], so a retry
/// after a committed-but-unconfirmed append
/// resolves as complete instead of duplicating
/// the entry.
///
/// A6f-2: the provider-management layer
/// (`crate::manage`) calls this gate unchanged
/// inside its own closure and layers its
/// management validation (duplicate names
/// against the effective provider list) over
/// the block this gate produces — the gate
/// itself gains no name check, and its
/// no-name-check behavior stays pinned by the
/// A6a matrix exactly as before. Widened to
/// `pub` in A7c for the same crate-boundary
/// reason as `AppendGate` above, and restored
/// to `pub(crate)` with it in A7d.
pub(crate) fn append_gate(
    provider: &Provider,
) -> impl FnOnce(Option<&str>) -> Result<String, AppendGate> + '_ {
    move |current| {
        let Some(text) = current else {
            return Err(AppendGate::Ineligible);
        };
        let Ok(value) = toml::from_str::<toml::Value>(text) else {
            return Err(AppendGate::Ineligible);
        };
        if provider_entry_present(&value, provider) {
            return Err(AppendGate::AlreadyPresent);
        }
        let mut providers_seen = false;
        for line in text.lines() {
            let t = line.trim_start();
            if !t.starts_with('[') {
                continue;
            }
            if t.starts_with("[[providers]]") {
                providers_seen = true;
                continue;
            }
            if !providers_seen && is_gevcard_header_line(t) {
                continue;
            }
            return Err(AppendGate::Ineligible);
        }
        Ok(provider_block(provider))
    }
}

/// Append a provider to `ai.toml` as a new
/// `[[providers]]` entry, with the full outcome
/// distinction (A6c-3): the gate's ineligibility
/// verdict, the already-committed resolution,
/// and typed persistence failures are three
/// different answers.
///
/// The write is the persistence mechanism's
/// atomic append-by-replacement (amendment 1):
/// the original bytes are re-read inside the
/// sidecar lock, the unchanged gate judges
/// *those* bytes, and the committed file is the
/// original bytes plus the block, replaced
/// atomically — every original byte preserved,
/// logically append-only, and never a general
/// TOML writer. An interrupted append leaves
/// the original bytes or the original plus the
/// whole block; the torn-file wedge the
/// physical append could leave is unreachable
/// through this path. Provider definitions are
/// the strict persistence class (amendment 3):
/// the lock wait is the 2-second management
/// deadline, and a failure is reported, never
/// absorbed.
pub fn try_append_provider_to_config(path: &std::path::Path, provider: &Provider) -> AppendAttempt {
    let opts = crate::persist::TransactOpts::new(Duration::from_secs(2));
    let result = crate::persist::append_locked(path, &opts, append_gate(provider));
    append_attempt_from_result(result)
}

/// The mapping from the persistence mechanism's
/// result to the append's detailed outcome — a
/// separate function so the mapping itself is
/// testable by fault injection (A6d): the
/// post-commit durability arm in particular
/// cannot be staged through a real directory-
/// fsync failure on demand, but it can be driven
/// here directly, which pins that a committed
/// append is reported as the commit it is.
pub(super) fn append_attempt_from_result(
    result: Result<
        crate::persist::AppendOutcome<AppendGate>,
        crate::persist::PersistError<std::convert::Infallible>,
    >,
) -> AppendAttempt {
    use crate::persist::{AppendOutcome as PersistAppendOutcome, PersistError};
    match result {
        Ok(PersistAppendOutcome::Appended) => AppendAttempt::Appended {
            durability_uncertain: false,
        },
        Ok(PersistAppendOutcome::Refused(AppendGate::Ineligible)) => AppendAttempt::Ineligible,
        Ok(PersistAppendOutcome::Refused(AppendGate::AlreadyPresent)) => {
            AppendAttempt::AlreadyCommitted
        }
        // The replace committed — the entry IS in
        // the file; only the durability
        // confirmation failed. Reported as the
        // commit it is (amendment 5), and any
        // retry resolves as AlreadyCommitted at
        // the gate rather than duplicating.
        Err(PersistError::PostCommitDurability(_)) => AppendAttempt::Appended {
            durability_uncertain: true,
        },
        // Non-UTF-8 contents are a property of
        // the file's contents, like unparseable
        // TOML: the gate's family, not an I/O
        // failure. (The physical append folded
        // this into FellBack through
        // `read_to_string` in the same way.)
        Err(PersistError::MalformedContent) => AppendAttempt::Ineligible,
        Err(PersistError::LockUnavailable(e)) => {
            AppendAttempt::Failed(AppendFailure::LockUnavailable(e))
        }
        Err(PersistError::LockContended) => AppendAttempt::Failed(AppendFailure::LockContended),
        Err(PersistError::ReadFailed(e)) => AppendAttempt::Failed(AppendFailure::ReadFailed(e)),
        Err(PersistError::PreCommit(e)) => AppendAttempt::Failed(AppendFailure::PreCommit(e)),
        Err(PersistError::Aborted(never)) => match never {},
    }
}

/// Append a provider to `ai.toml` — the
/// two-verdict compatibility surface over
/// [`try_append_provider_to_config`]: an append
/// that landed (including one already committed
/// by a previous attempt) is `Appended`; a gate
/// refusal and a persistence failure both fold
/// into `FellBack`, as they did when the
/// physical append could not tell them apart.
/// New callers use the detailed attempt.
pub fn append_provider_to_config(path: &std::path::Path, provider: &Provider) -> AppendOutcome {
    match try_append_provider_to_config(path, provider) {
        AppendAttempt::Appended { .. } | AppendAttempt::AlreadyCommitted => AppendOutcome::Appended,
        AppendAttempt::Ineligible | AppendAttempt::Failed(_) => AppendOutcome::FellBack,
    }
}

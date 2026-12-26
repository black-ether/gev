//! Private, bounded, asynchronous overflow spool for SHELL tool results.
//!
//! The collector hands sanitized UTF-8 fragments to a per-execution
//! [`SpillHandle`]. Collection never performs file I/O: a small
//! bounded queue feeds one writer thread. A file is created only when the
//! collector's inline bound is crossed, under a private Session-owned runtime
//! directory, and every artifact is bounded individually and across the live
//! Session. Files are retained for later SHELL calls during the Session and
//! removed on reset, cancellation and retirement.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use super::ExecutionId;
use crate::temp::RuntimeDir;

/// Per-artifact persisted byte ceiling (sanitized UTF-8).
pub const MAX_ARTIFACT_BYTES: usize = 8 * 1024 * 1024;
/// Aggregate live retained artifact bytes per Session.
pub const MAX_SESSION_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;
/// Maximum live retained artifact files per Session.
pub const MAX_SESSION_ARTIFACTS: usize = 32;
/// Bounded collector-to-writer queue. The floor covers the largest allowed
/// inline retention plus a decode window, so an overflow's initial sanitized
/// prefix fits without blocking collection.
pub const MAX_SPILL_QUEUE_BYTES: usize = super::HARD_MAX_OUTPUT_BYTES + 64 * 1024;
/// Maximum settle wait after execution/drain. Slow storage degrades to no
/// artifact reference rather than holding the turn indefinitely.
pub const WRITER_DEADLINE: Duration = Duration::from_secs(1);

const QUEUE_CHUNK_BYTES: usize = 16 * 1024;

/// Public classification of an execution's overflow artifact. The string
/// forms are stable recording/status values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactStatus {
    None,
    Available,
    PartialCap,
    PartialQuota,
    PartialQueue,
    PartialWrite,
    OmittedStorageUnavailable,
    OmittedStorageFailure,
    OmittedQuotaExhausted,
    OmittedFileLimit,
    OmittedWriteDeadline,
    OmittedCancelled,
    OmittedReferenceUnfit,
}

impl ArtifactStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Available => "available",
            Self::PartialCap => "partial_cap",
            Self::PartialQuota => "partial_quota",
            Self::PartialQueue => "partial_queue",
            Self::PartialWrite => "partial_write",
            Self::OmittedStorageUnavailable => "omitted_storage_unavailable",
            Self::OmittedStorageFailure => "omitted_storage_failure",
            Self::OmittedQuotaExhausted => "omitted_quota_exhausted",
            Self::OmittedFileLimit => "omitted_file_limit",
            Self::OmittedWriteDeadline => "omitted_write_deadline",
            Self::OmittedCancelled => "omitted_cancelled",
            Self::OmittedReferenceUnfit => "omitted_reference_unfit",
        }
    }

    pub fn is_partial(self) -> bool {
        matches!(
            self,
            Self::PartialCap | Self::PartialQuota | Self::PartialQueue | Self::PartialWrite
        )
    }
}

/// Optional artifact/range metadata carried beside a native tool result and
/// recorded without duplicating the file contents. The referenced file is a
/// private Session-owned temporary artifact: it remains available to later
/// SHELL calls only while that Session retains it (until reset, cancellation
/// of its staged exchange, or Session retirement), so recorded metadata is
/// historical evidence and never promises later readability.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArtifactReference {
    pub path: PathBuf,
    pub status: ArtifactStatus,
    pub persisted_bytes: usize,
    pub persisted_lines: usize,
    pub available_start_line: usize,
    pub available_end_line: usize,
    pub last_line_partial: bool,
    pub omitted_start_line: Option<usize>,
    pub omitted_end_line: Option<usize>,
    pub omitted_bytes: usize,
    pub omitted_lines: usize,
    pub total_bytes: usize,
    pub total_lines: usize,
}

impl ArtifactReference {
    /// Build exact 1-based ranges over the persisted prefix of the fully
    /// sanitized stream. `newline_count`/`ends_newline` describe the exact
    /// persisted bytes, never a claimed or partial write.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_persisted(
        path: PathBuf,
        status_hint: ArtifactStatus,
        persisted_bytes: usize,
        newline_count: usize,
        ends_newline: bool,
        total_bytes: usize,
        total_lines: usize,
    ) -> ArtifactReference {
        let persisted_lines = if persisted_bytes == 0 {
            0
        } else if ends_newline {
            newline_count
        } else {
            newline_count + 1
        };
        let complete = persisted_bytes >= total_bytes;
        let status = if complete {
            ArtifactStatus::Available
        } else if status_hint.is_partial() {
            status_hint
        } else {
            ArtifactStatus::PartialCap
        };
        let last_line_partial = !complete && persisted_bytes > 0 && !ends_newline;
        let (omitted_start_line, omitted_end_line, omitted_lines) = if complete {
            (None, None, 0)
        } else if persisted_bytes == 0 {
            if total_lines == 0 {
                (None, None, 0)
            } else {
                (Some(1), Some(total_lines), total_lines)
            }
        } else if last_line_partial {
            let start = persisted_lines;
            let count = total_lines.saturating_sub(persisted_lines) + 1;
            (Some(start), Some(total_lines), count)
        } else {
            let start = persisted_lines + 1;
            let count = total_lines.saturating_sub(persisted_lines);
            ((start <= total_lines).then_some(start), Some(total_lines), count)
        };
        ArtifactReference {
            path,
            status,
            persisted_bytes,
            persisted_lines,
            available_start_line: usize::from(persisted_lines > 0),
            available_end_line: persisted_lines,
            last_line_partial,
            omitted_start_line,
            omitted_end_line,
            omitted_bytes: total_bytes.saturating_sub(persisted_bytes),
            omitted_lines,
            total_bytes,
            total_lines,
        }
    }

    pub fn inline_notice(&self) -> String {
        let path = self.path.to_string_lossy();
        let mut lines = format!("available lines: ");
        if self.persisted_lines > 0 {
            lines.push_str(&format!("1-{}", self.available_end_line));
            if self.last_line_partial {
                lines.push_str(&format!(" (line {} partial)", self.available_end_line));
            }
        } else {
            lines.push_str("none");
        }
        let omitted = match (self.omitted_start_line, self.omitted_end_line) {
            (Some(start), Some(end)) => format!("{start}-{end}"),
            _ => "none".to_string(),
        };
        if self.status == ArtifactStatus::Available {
            format!(
                "[output artifact: {}; {lines}; omitted lines: {omitted}]",
                path
            )
        } else {
            format!(
                "[output artifact: {}; {lines}; omitted lines: {omitted}; artifact status: {}]",
                path,
                self.status.as_str()
            )
        }
    }

    /// Shorter equivalent used only when a configured inline byte budget
    /// cannot fit the full notice but can still carry path and exact ranges.
    pub fn compact_notice(&self) -> String {
        let path = self.path.to_string_lossy();
        let mut lines = String::new();
        if self.persisted_lines > 0 {
            lines.push_str(&format!("1-{}", self.available_end_line));
            if self.last_line_partial {
                lines.push_str(&format!(" (line {} partial)", self.available_end_line));
            }
        } else {
            lines.push_str("none");
        }
        let omitted = match (self.omitted_start_line, self.omitted_end_line) {
            (Some(start), Some(end)) => format!("{start}-{end}"),
            _ => "none".to_string(),
        };
        let status = if self.status == ArtifactStatus::Available {
            String::new()
        } else {
            format!("; {}", self.status.as_str())
        };
        format!(
            "[artifact: {path}; available lines: {lines}; omitted lines: {omitted}{status}]"
        )
    }
}

#[derive(Clone, Copy)]
struct SpoolLimits {
    artifact_bytes: usize,
    session_bytes: usize,
    session_files: usize,
    queue_bytes: usize,
    writer_deadline: Duration,
}

impl Default for SpoolLimits {
    fn default() -> Self {
        Self {
            artifact_bytes: MAX_ARTIFACT_BYTES,
            session_bytes: MAX_SESSION_ARTIFACT_BYTES,
            session_files: MAX_SESSION_ARTIFACTS,
            queue_bytes: MAX_SPILL_QUEUE_BYTES,
            writer_deadline: WRITER_DEADLINE,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SpoolFault {
    pub create_failure: bool,
    pub write_fail_after: Option<usize>,
    pub write_chunk_limit: Option<usize>,
    pub write_delay: Option<Duration>,
}

#[derive(Clone)]
pub(crate) struct SpoolManager {
    inner: Arc<Mutex<ManagerState>>,
    dir_create: Arc<Mutex<()>>,
}

struct ManagerState {
    limits: SpoolLimits,
    closed: bool,
    retained: HashMap<ExecutionId, RetainedArtifact>,
    retained_bytes: usize,
    charged_bytes: usize,
    reserved_files: usize,
    active: HashMap<ExecutionId, ActiveRecord>,
    dir: Option<RuntimeDir>,
    #[cfg(any(test, feature = "test-support"))]
    fault: SpoolFault,
}

struct ActiveRecord {
    shared: Weak<SpillShared>,
    cancelled: bool,
    path: Option<PathBuf>,
}

struct RetainedArtifact {
    path: PathBuf,
    bytes: usize,
}

struct FileReservation {
    artifact_cap: usize,
}

struct ReserveOutcome {
    reservation: FileReservation,
    path: PathBuf,
    file: File,
}

enum ReserveError {
    Cancelled,
    FileLimit,
    StorageUnavailable,
}

enum WriteReserveError {
    Cancelled,
    QuotaExhausted,
}

#[derive(Clone)]
struct WriterOutcome {
    status: ArtifactStatus,
    path: Option<PathBuf>,
    persisted_bytes: usize,
    newline_count: usize,
    ends_newline: bool,
}

struct SpillState {
    started: bool,
    input_closed: bool,
    queue_overflowed: bool,
    cancelled: bool,
    aborted: bool,
    writer_done: bool,
    chunks: VecDeque<Vec<u8>>,
    queued_bytes: usize,
    queue_cap: usize,
    settle_deadline: Option<Instant>,
    deadline_expired: bool,
    outcome: Option<WriterOutcome>,
}

struct SpillShared {
    execution_id: ExecutionId,
    manager: SpoolManager,
    state: Mutex<SpillState>,
    feed_cv: Condvar,
    done_cv: Condvar,
}

struct HandleToken {
    shared: Arc<SpillShared>,
}

impl Drop for HandleToken {
    fn drop(&mut self) {
        let running = {
            let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.writer_done {
                false
            } else {
                st.aborted = true;
                st.cancelled = true;
                self.shared.feed_cv.notify_all();
                true
            }
        };
        if running {
            self.shared
                .manager
                .cancel_execution(self.shared.execution_id);
        }
    }
}

/// Cloneable collector-side handle. Dropping the last handle aborts an
/// unfinished writer; a completed artifact stays registered with the Session.
#[derive(Clone)]
pub struct SpillHandle {
    token: Arc<HandleToken>,
}

impl PartialEq for SpillHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.token, &other.token)
    }
}

impl Eq for SpillHandle {}

impl std::fmt::Debug for SpillHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpillHandle")
            .field("execution_id", &self.token.shared.execution_id)
            .finish()
    }
}

pub(crate) struct SettledSpill {
    pub status: ArtifactStatus,
    pub path: Option<PathBuf>,
    pub persisted_bytes: usize,
    pub newline_count: usize,
    pub ends_newline: bool,
}

impl SpillHandle {
    fn new(manager: SpoolManager, execution_id: ExecutionId) -> Option<SpillHandle> {
        let limits = manager.limits();
        let shared = Arc::new(SpillShared {
            execution_id,
            manager: manager.clone(),
            state: Mutex::new(SpillState {
                started: false,
                input_closed: false,
                queue_overflowed: false,
                cancelled: false,
                aborted: false,
                writer_done: false,
                chunks: VecDeque::new(),
                queued_bytes: 0,
                queue_cap: limits.queue_bytes,
                settle_deadline: None,
                deadline_expired: false,
                outcome: None,
            }),
            feed_cv: Condvar::new(),
            done_cv: Condvar::new(),
        });
        let weak = Arc::downgrade(&shared);
        if !manager.register_active(execution_id, weak) {
            return None;
        }
        let thread_shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("gev-spool".to_string())
            .stack_size(256 * 1024)
            .spawn(move || run_writer(thread_shared));
        if spawned.is_err() {
            manager.unregister_active(execution_id, None);
            return None;
        }
        Some(SpillHandle {
            token: Arc::new(HandleToken { shared }),
        })
    }

    /// Collector crossed its inline bound: begin spilling the already
    /// sanitized prefix. This copies into the bounded queue only; no I/O.
    pub(crate) fn start(&self, bytes: &[u8]) {
        let mut st = self.shared().state.lock().unwrap_or_else(|e| e.into_inner());
        if st.started || st.cancelled || st.aborted || st.writer_done {
            return;
        }
        st.started = true;
        push_locked(&self.shared(), &mut st, bytes);
        self.shared().feed_cv.notify_all();
    }

    pub(crate) fn push(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut st = self.shared().state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.started || st.input_closed || st.queue_overflowed || st.cancelled || st.aborted || st.writer_done {
            return;
        }
        if push_locked(&self.shared(), &mut st, bytes) {
            self.shared().feed_cv.notify_all();
        }
    }

    pub(crate) fn finish_input(&self) {
        let mut st = self.shared().state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.started {
            st.input_closed = true;
            self.shared().feed_cv.notify_all();
            return;
        }
        st.input_closed = true;
        self.shared().feed_cv.notify_all();
    }

    pub(crate) fn finish_empty(&self) {
        let mut st = self.shared().state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.started {
            st.input_closed = true;
            self.shared().feed_cv.notify_all();
        }
    }

    /// Wait for the writer to settle, bounded by the writer deadline.
    /// This is used off the Session poll path (for example by the custody
    /// joiner on cancellation).
    pub(crate) fn settle(&self, deadline: Duration) -> SettledSpill {
        let shared = self.shared();
        let until = Instant::now() + deadline;
        let mut expired = false;
        {
            let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.started && !st.input_closed {
                st.input_closed = true;
                shared.feed_cv.notify_all();
            }
            let deadline_at = *st.settle_deadline.get_or_insert(until);
            loop {
                if st.deadline_expired {
                    expired = true;
                    break;
                }
                if st.writer_done {
                    break;
                }
                let Some(remaining) = deadline_at.checked_duration_since(Instant::now()) else {
                    st.deadline_expired = true;
                    st.cancelled = true;
                    shared.feed_cv.notify_all();
                    expired = true;
                    break;
                };
                let (next, timeout) = shared
                    .done_cv
                    .wait_timeout(st, remaining)
                    .unwrap_or_else(|e| e.into_inner());
                st = next;
                if timeout.timed_out()
                    && !st.writer_done
                    && !st.deadline_expired
                {
                    st.deadline_expired = true;
                    st.cancelled = true;
                    shared.feed_cv.notify_all();
                    expired = true;
                    break;
                }
            }
        }
        if expired {
            shared.manager.cancel_execution(shared.execution_id);
            return deadline_settled();
        }
        self.settled_outcome()
    }

    /// Non-blocking settle check for the Session poll path. Returns `None`
    /// while the writer is still within its deadline; once the writer is
    /// done or the deadline expires, returns the final result without
    /// waiting.
    pub(crate) fn poll_settle(&self, deadline: Duration) -> Option<SettledSpill> {
        let shared = self.shared();
        let mut expired = false;
        {
            let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.started && !st.input_closed {
                st.input_closed = true;
                shared.feed_cv.notify_all();
            }
            if st.deadline_expired {
                expired = true;
            } else if !st.writer_done {
                let deadline_at = *st.settle_deadline.get_or_insert(Instant::now() + deadline);
                if Instant::now() >= deadline_at {
                    st.deadline_expired = true;
                    st.cancelled = true;
                    shared.feed_cv.notify_all();
                    expired = true;
                } else {
                    return None;
                }
            }
        }
        if expired {
            shared.manager.cancel_execution(shared.execution_id);
            return Some(deadline_settled());
        }
        Some(self.settled_outcome())
    }

    fn settled_outcome(&self) -> SettledSpill {
        let shared = self.shared();
        let outcome = {
            let st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            st.outcome.clone()
        };
        let Some(outcome) = outcome else {
            return SettledSpill {
                status: ArtifactStatus::None,
                path: None,
                persisted_bytes: 0,
                newline_count: 0,
                ends_newline: false,
            };
        };
        let path = outcome.path.as_ref().and_then(|path| {
            shared
                .manager
                .artifact_matches(shared.execution_id, path, outcome.persisted_bytes)
                .then(|| path.clone())
        });
        if outcome.path.is_some() && path.is_none() {
            return SettledSpill {
                status: ArtifactStatus::OmittedCancelled,
                path: None,
                persisted_bytes: 0,
                newline_count: 0,
                ends_newline: false,
            };
        }
        SettledSpill {
            status: outcome.status,
            path,
            persisted_bytes: outcome.persisted_bytes,
            newline_count: outcome.newline_count,
            ends_newline: outcome.ends_newline,
        }
    }

    pub(crate) fn deadline(&self) -> Duration {
        self.shared().manager.writer_deadline()
    }

    pub(crate) fn discard(&self) {
        self.shared()
            .manager
            .cancel_execution(self.shared().execution_id);
    }

    fn shared(&self) -> &Arc<SpillShared> {
        &self.token.shared
    }
}

fn push_locked(shared: &SpillShared, st: &mut SpillState, bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    if st.queued_bytes.saturating_add(bytes.len()) > st.queue_cap {
        st.queue_overflowed = true;
        shared.feed_cv.notify_all();
        return false;
    }
    let mut start = 0usize;
    while start < bytes.len() {
        let take = (bytes.len() - start).min(QUEUE_CHUNK_BYTES);
        let take = utf8_floor(&bytes[start..start + take], take);
        let take = if take == 0 {
            // A single character larger than the queue chunk size: retain it
            // intact rather than splitting UTF-8.
            let rest = &bytes[start..];
            std::str::from_utf8(rest)
                .ok()
                .and_then(|s| s.chars().next())
                .map(char::len_utf8)
                .unwrap_or(rest.len())
        } else {
            take
        };
        st.chunks.push_back(bytes[start..start + take].to_vec());
        start += take;
    }
    st.queued_bytes += bytes.len();
    true
}

impl Default for SpoolManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SpoolManager {
    pub(crate) fn new() -> SpoolManager {
        SpoolManager {
            inner: Arc::new(Mutex::new(ManagerState {
                limits: SpoolLimits::default(),
                closed: false,
                retained: HashMap::new(),
                retained_bytes: 0,
                charged_bytes: 0,
                reserved_files: 0,
                active: HashMap::new(),
                dir: None,
                #[cfg(any(test, feature = "test-support"))]
                fault: SpoolFault::default(),
            })),
            dir_create: Arc::new(Mutex::new(())),
        }
    }

    pub(crate) fn handle_for(&self, execution_id: ExecutionId) -> Option<SpillHandle> {
        SpillHandle::new(self.clone(), execution_id)
    }

    fn limits(&self) -> SpoolLimits {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .limits
    }

    fn register_active(&self, execution_id: ExecutionId, shared: Weak<SpillShared>) -> bool {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if st.closed {
            return false;
        }
        st.active.insert(
            execution_id,
            ActiveRecord {
                shared,
                cancelled: false,
                path: None,
            },
        );
        true
    }

    fn release_file_slot(&self) {
        let cleanup = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.reserved_files = st.reserved_files.saturating_sub(1);
            maybe_cleanup_dir(&mut st)
        };
        drop(cleanup);
    }

    fn ensure_dir(&self) -> Result<Option<PathBuf>, ()> {
        let _guard = self.dir_create.lock().unwrap_or_else(|e| e.into_inner());
        {
            let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if st.closed {
                return Ok(None);
            }
            if let Some(dir) = &st.dir {
                return Ok(Some(dir.path().to_path_buf()));
            }
        }
        let created = RuntimeDir::create("spool").map_err(|_| ())?;
        let path = created.path().to_path_buf();
        let mut discard = None;
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if st.closed {
                discard = Some(created);
            } else if st.dir.is_none() {
                st.dir = Some(created);
            } else {
                discard = Some(created);
            }
        }
        drop(discard);
        if self.inner.lock().unwrap_or_else(|e| e.into_inner()).closed {
            return Ok(None);
        }
        Ok(Some(path))
    }

    fn reserve_artifact(&self, execution_id: ExecutionId) -> Result<ReserveOutcome, ReserveError> {
        let (mut dir_path, artifact_cap) = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if st.closed {
                return Err(ReserveError::Cancelled);
            }
            #[cfg(any(test, feature = "test-support"))]
            if st.fault.create_failure {
                return Err(ReserveError::StorageUnavailable);
            }
            if st.retained.len().saturating_add(st.reserved_files) >= st.limits.session_files {
                return Err(ReserveError::FileLimit);
            }
            st.reserved_files += 1;
            (
                st.dir.as_ref().map(|dir| dir.path().to_path_buf()),
                st.limits.artifact_bytes,
            )
        };
        if dir_path.is_none() {
            match self.ensure_dir() {
                Ok(Some(path)) => dir_path = Some(path),
                Ok(None) => {
                    self.release_file_slot();
                    return Err(ReserveError::Cancelled);
                }
                Err(()) => {
                    self.release_file_slot();
                    return Err(ReserveError::StorageUnavailable);
                }
            }
        }
        let root = dir_path.expect("directory ensured above");
        let (path, file) = match RuntimeDir::create_file_in(&root, "output", Some("txt")) {
            Ok(result) => result,
            Err(_) => {
                self.release_file_slot();
                return Err(ReserveError::StorageUnavailable);
            }
        };
        let rejected = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let cancelled = st.closed
                || st
                    .active
                    .get(&execution_id)
                    .map_or(true, |entry| entry.cancelled);
            if cancelled {
                st.reserved_files = st.reserved_files.saturating_sub(1);
                Some(ReserveError::Cancelled)
            } else if let Some(entry) = st.active.get_mut(&execution_id) {
                entry.path = Some(path.clone());
                None
            } else {
                st.reserved_files = st.reserved_files.saturating_sub(1);
                Some(ReserveError::Cancelled)
            }
        };
        if let Some(err) = rejected {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(err);
        }
        Ok(ReserveOutcome {
            reservation: FileReservation { artifact_cap },
            path,
            file,
        })
    }

    fn reserve_write_bytes(
        &self,
        execution_id: ExecutionId,
        wanted: usize,
    ) -> Result<usize, WriteReserveError> {
        if wanted == 0 {
            return Ok(0);
        }
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if st.closed {
            return Err(WriteReserveError::Cancelled);
        }
        let cancelled = st
            .active
            .get(&execution_id)
            .map_or(true, |entry| entry.cancelled);
        if cancelled {
            return Err(WriteReserveError::Cancelled);
        }
        let remaining = st.limits.session_bytes.saturating_sub(st.charged_bytes);
        let grant = wanted.min(remaining);
        if grant == 0 {
            return Err(WriteReserveError::QuotaExhausted);
        }
        st.charged_bytes = st.charged_bytes.saturating_add(grant);
        Ok(grant)
    }

    fn release_write_bytes(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.charged_bytes = st.charged_bytes.saturating_sub(bytes);
    }

    fn settle_writer(
        &self,
        execution_id: ExecutionId,
        reservation: Option<FileReservation>,
        path: Option<PathBuf>,
        persisted_bytes: usize,
        status_hint: ArtifactStatus,
        force_discard: bool,
    ) -> (ArtifactStatus, Option<PathBuf>) {
        let (final_status, retained_path, removed, cleanup) = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if reservation.is_some() {
                st.reserved_files = st.reserved_files.saturating_sub(1);
            }
            let mut cancelled = force_discard || st.closed;
            let active_cancelled = st
                .active
                .get(&execution_id)
                .map(|entry| entry.cancelled)
                .unwrap_or(true);
            cancelled |= active_cancelled;
            let mut retained_path = None;
            let mut final_status = status_hint;
            let mut removed = Vec::new();
            let had_path = path.is_some();
            if !cancelled && persisted_bytes > 0 {
                if let Some(path) = path {
                    st.retained.insert(
                        execution_id,
                        RetainedArtifact {
                            path: path.clone(),
                            bytes: persisted_bytes,
                        },
                    );
                    st.retained_bytes = st.retained_bytes.saturating_add(persisted_bytes);
                    retained_path = Some(path);
                }
            } else {
                if had_path {
                    final_status = if cancelled {
                        ArtifactStatus::OmittedCancelled
                    } else {
                        status_hint
                    };
                    if let Some(path) = path {
                        removed.push(path);
                    }
                }
                st.charged_bytes = st.charged_bytes.saturating_sub(persisted_bytes);
            }
            if let Some(entry) = st.active.get(&execution_id) {
                if let Some(active_path) = &entry.path {
                    if !had_path {
                        removed.push(active_path.clone());
                    }
                }
            }
            st.active.remove(&execution_id);
            let cleanup = maybe_cleanup_dir(&mut st);
            (final_status, retained_path, removed, cleanup)
        };
        for path in removed {
            let _ = fs::remove_file(path);
        }
        drop(cleanup);
        (final_status, retained_path)
    }

    fn unregister_active(&self, execution_id: ExecutionId, path: Option<PathBuf>) {
        let (removed, cleanup) = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let known = st
                .active
                .remove(&execution_id)
                .and_then(|entry| entry.path);
            let mut removed = Vec::new();
            if let Some(p) = path.or(known) {
                // Only remove a file that was never handed to the retained map.
                if !st
                    .retained
                    .values()
                    .any(|artifact| artifact.path == p)
                {
                    removed.push(p);
                }
            }
            let cleanup = maybe_cleanup_dir(&mut st);
            (removed, cleanup)
        };
        for p in removed {
            let _ = fs::remove_file(p);
        }
        drop(cleanup);
    }

    fn artifact_matches(&self, execution_id: ExecutionId, path: &Path, bytes: usize) -> bool {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.retained
            .get(&execution_id)
            .is_some_and(|artifact| artifact.path == path && artifact.bytes == bytes)
    }

    pub(crate) fn cancel_execution(&self, execution_id: ExecutionId) {
        let (weak, removed, cleanup) = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let mut removed = Vec::new();
            if let Some(artifact) = st.retained.remove(&execution_id) {
                st.retained_bytes = st.retained_bytes.saturating_sub(artifact.bytes);
                st.charged_bytes = st.charged_bytes.saturating_sub(artifact.bytes);
                removed.push(artifact.path);
            }
            let mut weak = None;
            if let Some(entry) = st.active.get_mut(&execution_id) {
                entry.cancelled = true;
                weak = Some(entry.shared.clone());
                if let Some(path) = &entry.path {
                    removed.push(path.clone());
                }
            }
            let cleanup = if st.active.is_empty() && st.retained.is_empty() && st.reserved_files == 0 {
                st.dir.take()
            } else {
                None
            };
            (weak, removed, cleanup)
        };
        for path in removed {
            let _ = fs::remove_file(path);
        }
        if let Some(weak) = weak {
            if let Some(shared) = weak.upgrade() {
                let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                state.cancelled = true;
                shared.feed_cv.notify_all();
            }
        }
        drop(cleanup);
    }

    pub(crate) fn reset(&self) {
        self.clear(false);
    }

    pub(crate) fn close(&self) {
        self.clear(true);
    }

    fn clear(&self, close: bool) {
        let (removed, active, cleanup) = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if close {
                st.closed = true;
            }
            let mut removed = Vec::new();
            let mut removed_bytes = 0usize;
            for (_, artifact) in st.retained.drain() {
                removed_bytes = removed_bytes.saturating_add(artifact.bytes);
                removed.push(artifact.path);
            }
            st.retained_bytes = 0;
            st.charged_bytes = st.charged_bytes.saturating_sub(removed_bytes);
            let mut active = Vec::new();
            for entry in st.active.values_mut() {
                entry.cancelled = true;
                let path = entry.path.clone();
                active.push((entry.shared.clone(), path));
            }
            let cleanup = if st.active.is_empty() && st.reserved_files == 0 {
                st.dir.take()
            } else {
                None
            };
            (removed, active, cleanup)
        };
        for path in removed {
            let _ = fs::remove_file(path);
        }
        for (weak, path) in active {
            if let Some(path) = path {
                let _ = fs::remove_file(path);
            }
            if let Some(shared) = weak.upgrade() {
                let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                state.cancelled = true;
                shared.feed_cv.notify_all();
            }
        }
        drop(cleanup);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_fault(&self, fault: SpoolFault) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fault = fault;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn counts(&self) -> (usize, usize, usize) {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (st.retained.len(), st.retained_bytes, st.active.len())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_limits(
        &self,
        artifact_bytes: usize,
        session_bytes: usize,
        session_files: usize,
        writer_deadline: Duration,
    ) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.limits.artifact_bytes = artifact_bytes;
        st.limits.session_bytes = session_bytes;
        st.limits.session_files = session_files;
        st.limits.writer_deadline = writer_deadline;
    }

    fn fault_snapshot(&self) -> FaultSnapshot {
        #[cfg(any(test, feature = "test-support"))]
        {
            let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            FaultSnapshot {
                write_fail_after: st.fault.write_fail_after,
                write_chunk_limit: st.fault.write_chunk_limit,
                write_delay: st.fault.write_delay,
            }
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            FaultSnapshot::default()
        }
    }

    fn writer_deadline(&self) -> Duration {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .limits
            .writer_deadline
    }
}

#[derive(Default, Clone, Copy)]
struct FaultSnapshot {
    write_fail_after: Option<usize>,
    write_chunk_limit: Option<usize>,
    write_delay: Option<Duration>,
}

fn deadline_settled() -> SettledSpill {
    SettledSpill {
        status: ArtifactStatus::OmittedWriteDeadline,
        path: None,
        persisted_bytes: 0,
        newline_count: 0,
        ends_newline: false,
    }
}

fn maybe_cleanup_dir(st: &mut ManagerState) -> Option<RuntimeDir> {
    if st.active.is_empty() && st.retained.is_empty() && st.reserved_files == 0 {
        st.dir.take()
    } else {
        None
    }
}

fn run_writer(shared: Arc<SpillShared>) {
    let mut reservation: Option<FileReservation> = None;
    let mut path: Option<PathBuf> = None;
    let mut file: Option<File> = None;
    let mut persisted = 0usize;
    let mut newlines = 0usize;
    let mut last_ends_newline = false;
    let mut partial: Option<ArtifactStatus> = None;
    let mut fault = shared.manager.fault_snapshot();
    let mut delayed = false;

    loop {
        let mut overflow_stop = false;
        let chunk = {
            let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if st.cancelled || st.aborted {
                    drop(st);
                    discard_writer(
                        &shared,
                        reservation.take(),
                        path.take(),
                        file.take(),
                        persisted,
                        ArtifactStatus::OmittedCancelled,
                    );
                    return;
                }
                if st.writer_done {
                    return;
                }
                if let Some(chunk) = st.chunks.pop_front() {
                    st.queued_bytes = st.queued_bytes.saturating_sub(chunk.len());
                    break Some(chunk);
                }
                if !st.started {
                    if st.input_closed {
                        drop(st);
                        shared.manager.unregister_active(shared.execution_id, path.take());
                        let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.chunks.clear();
                        st.queued_bytes = 0;
                        st.writer_done = true;
                        st.outcome = Some(WriterOutcome {
                            status: ArtifactStatus::None,
                            path: None,
                            persisted_bytes: 0,
                            newline_count: 0,
                            ends_newline: false,
                        });
                        shared.done_cv.notify_all();
                        return;
                    }
                    st = shared.feed_cv.wait(st).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                if st.input_closed || st.queue_overflowed {
                    overflow_stop = st.queue_overflowed;
                    break None;
                }
                st = shared.feed_cv.wait(st).unwrap_or_else(|e| e.into_inner());
            }
        };
        let chunk = match chunk {
            Some(chunk) => chunk,
            None => {
                if overflow_stop && partial.is_none() {
                    partial = Some(ArtifactStatus::PartialQueue);
                }
                break;
            }
        };
        if reservation.is_none() {
            match shared.manager.reserve_artifact(shared.execution_id) {
                Ok(outcome) => {
                    reservation = Some(outcome.reservation);
                    path = Some(outcome.path);
                    file = Some(outcome.file);
                    fault = shared.manager.fault_snapshot();
                }
                Err(err) => {
                    let status = match err {
                        ReserveError::Cancelled => ArtifactStatus::OmittedCancelled,
                        ReserveError::FileLimit => ArtifactStatus::OmittedFileLimit,
                        ReserveError::StorageUnavailable => {
                            ArtifactStatus::OmittedStorageUnavailable
                        }
                    };
                    finish_without_artifact(&shared, status);
                    return;
                }
            }
        }
        let cap = reservation.as_ref().expect("reserved above").artifact_cap;
        if persisted >= cap {
            partial = Some(ArtifactStatus::PartialCap);
            break;
        }
        // A cancellation observed between chunks removes the artifact.
        {
            let st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.cancelled || st.aborted {
                drop(st);
                discard_writer(
                    &shared,
                    reservation.take(),
                    path.take(),
                    file.take(),
                    persisted,
                    ArtifactStatus::OmittedCancelled,
                );
                return;
            }
        }
        let mut slice: &[u8] = &chunk;
        let remaining = cap - persisted;
        if slice.len() > remaining {
            slice = &slice[..remaining];
            partial = Some(ArtifactStatus::PartialCap);
        }
        let valid_len = utf8_floor(slice, slice.len());
        slice = &slice[..valid_len];

        if let Some(fail_after) = fault.write_fail_after {
            if persisted >= fail_after {
                partial = Some(ArtifactStatus::PartialWrite);
                break;
            }
            if persisted + slice.len() > fail_after {
                let limit = fail_after - persisted;
                let limit = utf8_floor(slice, limit);
                slice = &slice[..limit];
                partial = Some(ArtifactStatus::PartialWrite);
            } else if persisted + slice.len() == fail_after {
                partial = Some(ArtifactStatus::PartialWrite);
            }
        }
        if let Some(delay) = fault.write_delay {
            if !delayed && !slice.is_empty() {
                delayed = true;
                if !sleep_cancellable(&shared, delay) {
                    discard_writer(
                        &shared,
                        reservation.take(),
                        path.take(),
                        file.take(),
                        persisted,
                        ArtifactStatus::OmittedCancelled,
                    );
                    return;
                }
            }
        }
        if slice.is_empty() {
            if partial.is_some() {
                break;
            }
            continue;
        }
        let wanted = slice.len();
        let grant = match shared
            .manager
            .reserve_write_bytes(shared.execution_id, wanted)
        {
            Ok(grant) => grant,
            Err(WriteReserveError::Cancelled) => {
                discard_writer(
                    &shared,
                    reservation.take(),
                    path.take(),
                    file.take(),
                    persisted,
                    ArtifactStatus::OmittedCancelled,
                );
                return;
            }
            Err(WriteReserveError::QuotaExhausted) => {
                partial = Some(ArtifactStatus::PartialQuota);
                break;
            }
        };
        let quota_truncated = grant < wanted;
        let slice = if quota_truncated {
            let valid = utf8_floor(slice, grant);
            if valid == 0 {
                shared.manager.release_write_bytes(grant);
                partial = Some(ArtifactStatus::PartialQuota);
                break;
            }
            shared.manager.release_write_bytes(grant - valid);
            &slice[..valid]
        } else {
            slice
        };
        if quota_truncated && !matches!(partial, Some(ArtifactStatus::PartialWrite)) {
            partial = Some(ArtifactStatus::PartialQuota);
        }
        let f = file.as_mut().expect("file reserved");
        let (written_now, err) = write_slice(
            f,
            slice,
            fault.write_chunk_limit,
            persisted,
            fault.write_fail_after,
            &shared,
        );
        if let Some(err) = err {
            let _ = err;
            let valid = utf8_floor(slice, written_now);
            let target = persisted + valid;
            if f.set_len(target as u64).is_err() {
                drop(file.take());
                shared.manager.release_write_bytes(slice.len());
                discard_writer(
                    &shared,
                    reservation.take(),
                    path.take(),
                    None,
                    persisted,
                    ArtifactStatus::OmittedStorageFailure,
                );
                return;
            }
            add_stats(&slice[..valid], &mut newlines, &mut last_ends_newline);
            persisted = target;
            shared.manager.release_write_bytes(slice.len() - valid);
            partial = Some(ArtifactStatus::PartialWrite);
            break;
        }
        add_stats(slice, &mut newlines, &mut last_ends_newline);
        persisted += slice.len();
        if quota_truncated {
            break;
        }
        if let Some(fail_after) = fault.write_fail_after {
            if persisted >= fail_after {
                partial = Some(ArtifactStatus::PartialWrite);
                break;
            }
        }
        if slice.len() < chunk.len() {
            break;
        }
    }
    // Flush only after all writes; a failure retains the already written prefix.
    if let Some(f) = file.as_mut() {
        if f.flush().is_err() && persisted > 0 {
            partial = Some(ArtifactStatus::PartialWrite);
        }
    }
    drop(file.take());
    let reservation = reservation.take();
    let path = path.take();
    if persisted == 0 {
        let status = match partial {
            Some(ArtifactStatus::PartialWrite) | None => ArtifactStatus::OmittedStorageFailure,
            Some(ArtifactStatus::PartialQuota) => ArtifactStatus::OmittedQuotaExhausted,
            Some(status) => status,
        };
        let (status, _) = shared.manager.settle_writer(
            shared.execution_id,
            reservation,
            path,
            0,
            status,
            false,
        );
        {
            let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            st.chunks.clear();
            st.queued_bytes = 0;
            st.outcome = Some(WriterOutcome {
                status,
                path: None,
                persisted_bytes: 0,
                newline_count: 0,
                ends_newline: false,
            });
            st.writer_done = true;
        }
        shared.done_cv.notify_all();
        return;
    }
    let status_hint = partial.unwrap_or(ArtifactStatus::Available);
    let (status, retained) = shared.manager.settle_writer(
        shared.execution_id,
        reservation,
        path,
        persisted,
        status_hint,
        false,
    );
    {
        let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        st.chunks.clear();
        st.queued_bytes = 0;
        st.outcome = Some(WriterOutcome {
            status,
            path: retained.clone(),
            persisted_bytes: persisted,
            newline_count: newlines,
            ends_newline: last_ends_newline,
        });
        st.writer_done = true;
    }
    shared.done_cv.notify_all();
}

fn finish_without_artifact(shared: &SpillShared, status: ArtifactStatus) {
    {
        let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        st.chunks.clear();
        st.queued_bytes = 0;
        st.outcome = Some(WriterOutcome {
            status,
            path: None,
            persisted_bytes: 0,
            newline_count: 0,
            ends_newline: false,
        });
        st.writer_done = true;
    }
    shared.manager.unregister_active(shared.execution_id, None);
    shared.done_cv.notify_all();
}

fn discard_writer(
    shared: &SpillShared,
    reservation: Option<FileReservation>,
    path: Option<PathBuf>,
    file: Option<File>,
    persisted: usize,
    status: ArtifactStatus,
) {
    drop(file);
    let (status, _) = shared.manager.settle_writer(
        shared.execution_id,
        reservation,
        path,
        persisted,
        status,
        true,
    );
    let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    st.chunks.clear();
    st.queued_bytes = 0;
    st.outcome = Some(WriterOutcome {
        status,
        path: None,
        persisted_bytes: 0,
        newline_count: 0,
        ends_newline: false,
    });
    st.writer_done = true;
    shared.done_cv.notify_all();
}

fn write_slice(
    file: &mut File,
    slice: &[u8],
    chunk_limit: Option<usize>,
    persisted_before: usize,
    fail_after: Option<usize>,
    shared: &SpillShared,
) -> (usize, Option<io::Error>) {
    let mut off = 0usize;
    while off < slice.len() {
        {
            let st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.cancelled || st.aborted {
                return (off, Some(io::Error::new(io::ErrorKind::Interrupted, "cancelled")));
            }
        }
        let mut take = slice.len() - off;
        if let Some(limit) = chunk_limit {
            take = take.min(limit.max(1));
        }
        if let Some(fail_after) = fail_after {
            let remaining = fail_after.saturating_sub(persisted_before + off);
            if remaining == 0 {
                return (
                    off,
                    Some(io::Error::new(io::ErrorKind::Other, "injected write failure")),
                );
            }
            take = take.min(remaining);
        }
        match file.write(&slice[off..off + take]) {
            Ok(0) => {
                return (
                    off,
                    Some(io::Error::new(io::ErrorKind::WriteZero, "write returned 0")),
                )
            }
            Ok(n) => off += n,
            Err(err) => return (off, Some(err)),
        }
    }
    (off, None)
}

fn sleep_cancellable(shared: &SpillShared, delay: Duration) -> bool {
    let deadline = Instant::now() + delay;
    loop {
        {
            let st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.cancelled || st.aborted {
                return false;
            }
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(10)));
    }
}

fn utf8_floor(bytes: &[u8], at: usize) -> usize {
    let mut at = at.min(bytes.len());
    if at == bytes.len() && std::str::from_utf8(bytes).is_ok() {
        return at;
    }
    while at > 0 && std::str::from_utf8(&bytes[..at]).is_err() {
        at -= 1;
    }
    at
}

fn add_stats(slice: &[u8], newlines: &mut usize, last_ends_newline: &mut bool) {
    if slice.is_empty() {
        return;
    }
    *newlines += slice.iter().filter(|b| **b == b'\n').count();
    *last_ends_newline = slice.ends_with(b"\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_ranges_distinguish_complete_newline_and_partial_lines() {
        let full = ArtifactReference::from_persisted(
            PathBuf::from("/tmp/a"),
            ArtifactStatus::Available,
            4,
            2,
            true,
            4,
            2,
        );
        assert_eq!(full.status, ArtifactStatus::Available);
        assert_eq!((full.available_start_line, full.available_end_line), (1, 2));
        assert!(!full.last_line_partial);
        assert_eq!((full.omitted_start_line, full.omitted_end_line), (None, None));
        assert_eq!(full.omitted_bytes, 0);

        let prefix = ArtifactReference::from_persisted(
            PathBuf::from("/tmp/a"),
            ArtifactStatus::PartialCap,
            2,
            1,
            true,
            4,
            2,
        );
        assert_eq!(prefix.status, ArtifactStatus::PartialCap);
        assert_eq!((prefix.available_start_line, prefix.available_end_line), (1, 1));
        assert!(!prefix.last_line_partial);
        assert_eq!((prefix.omitted_start_line, prefix.omitted_end_line), (Some(2), Some(2)));
        assert_eq!(prefix.omitted_lines, 1);
        assert_eq!(prefix.omitted_bytes, 2);

        let partial = ArtifactReference::from_persisted(
            PathBuf::from("/tmp/a"),
            ArtifactStatus::PartialWrite,
            1,
            0,
            false,
            4,
            2,
        );
        assert_eq!(partial.status, ArtifactStatus::PartialWrite);
        assert_eq!((partial.available_start_line, partial.available_end_line), (1, 1));
        assert!(partial.last_line_partial);
        assert_eq!((partial.omitted_start_line, partial.omitted_end_line), (Some(1), Some(2)));
        assert_eq!(partial.omitted_lines, 2);

        let none = ArtifactReference::from_persisted(
            PathBuf::from("/tmp/a"),
            ArtifactStatus::OmittedStorageFailure,
            0,
            0,
            false,
            4,
            2,
        );
        assert_eq!((none.available_start_line, none.available_end_line), (0, 0));
        assert_eq!((none.omitted_start_line, none.omitted_end_line), (Some(1), Some(2)));
    }

    #[test]
    fn utf8_floor_never_cuts_a_code_point() {
        let text = "界界";
        let bytes = text.as_bytes();
        assert_eq!(utf8_floor(bytes, 0), 0);
        assert_eq!(utf8_floor(bytes, 1), 0);
        assert_eq!(utf8_floor(bytes, 2), 0);
        assert_eq!(utf8_floor(bytes, 3), 3);
        assert_eq!(utf8_floor(bytes, 4), 3);
        assert_eq!(utf8_floor(bytes, 5), 3);
        assert_eq!(utf8_floor(bytes, 6), 6);
    }
}

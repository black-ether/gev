//! Unix shell resolution and prepared-request transport (SE2a.2).
//!
//! This module is the integrating layer between SE1's pinned
//! contract and SE2a.1's accepted Unix supervisor:
//!
//! - [`resolve_unix_shell`] resolves a shell selection against a
//!   supplied environment (never the process environment) into the
//!   pinned [`ResolvedShell`] — dialect plus absolute executable.
//!   This slice's Unix transport covers **Bash and POSIX sh only**:
//!   an explicit selection of anything else (including `pwsh` /
//!   PowerShell 7, whose transport proof is assigned to SE2b, and
//!   PowerShell 5.1, a deferred generation-only dialect) is
//!   *refused*, never silently substituted. Discovery (no explicit
//!   selection) prefers Bash and falls back to POSIX sh only when
//!   Bash is unavailable — a discovery-time decision, never a
//!   post-failure retry.
//! - [`spec_from_prepared`] translates a [`PreparedExecRequest`]
//!   into a [`UnixProcessSpec`] for [`execute_process`], carrying
//!   the execution ID, executable, effective absolute cwd, child
//!   environment, timeout and clamp metadata through unchanged.
//!   The pinned executable and cwd are re-checked at execution;
//!   nothing is re-resolved: no second PATH search, no retry on
//!   another shell, no fallback to an ancestor directory. (An
//!   existence/access re-check cannot prove file *identity* — a
//!   path swapped between preparation and execution is the
//!   documented A5 non-guarantee, not something this layer claims
//!   to close.)
//! - Invocation is non-login and non-interactive with no startup
//!   profiles: Bash runs `--noprofile --norc -c -- <command>
//!   gev-exec`, sh runs `-c -- <command> gev-exec`. The `--`
//!   terminates the shell's own invocation option parsing, so the
//!   command text — exactly one argument — is taken as the
//!   command string even when it begins with `-` or `+`, and the
//!   trailing operand becomes the command's `$0`. (Without the
//!   `--`, a leading-dash command is consumed as an invocation
//!   option — `-n` silently exits 0, `--help` prints shell usage
//!   — and a leading-`+` command promotes `gev-exec` into the
//!   command-string role, executing a PATH-resolved program of
//!   that name; both measured on bash and dash, SE2a.2 correction
//!   B1.) There is no extra eval layer, no interpolation, no
//!   temporary script file and no silent truncation. Startup-file
//!   injection through the environment is handled above this
//!   layer: preparation's J-1 policy (`build_child_environment`)
//!   removes `BASH_ENV`/`ENV`, and non-interactive sh does not
//!   read `ENV` at all.
//! - Transport capacity is enforced before spawn (see
//!   `transport_size_error` in the supervisor module): per-string
//!   and aggregate argv/environment limits, with terminators,
//!   pointer vectors and an invocation-overhead reserve accounted.
//!   That capacity is distinct from the 128 KiB proposal ceiling
//!   (`MAX_SHELL_COMMAND_BYTES`), which bounds the model-facing
//!   source at parse time.
//!
//! Timeout domain: preparation (Session) owns the 120 s default
//! and the 600 s ceiling with clamp reporting. This layer
//! validates the pinned domain — a prepared timeout must be
//! non-zero and at most [`MAX_SHELL_TIMEOUT_S`] seconds — and
//! rejects anything outside it as a proven pre-exec failure; the
//! supervisor's own low-level short-timeout behaviour is
//! unchanged. Time spent inside the output consumer callback is
//! outside the supervisor's waits (documented on
//! `execute_process`); bounded consumer enforcement is SE2a.3.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::collector::BoundedCollector;
use super::unix::{
    execute_process, execute_process_registered, test_seams, transport_size_error, CustodyRegistry,
    DrainReport, DrainStop, UnixProcessSpec,
};
use super::{
    build_child_environment, env_names_equal, CleanupStatus, CustodyId, CustodyReport, DispatchId,
    ExecControl, ExecDialect, ExecOutcome, ExecResult, ExecutionSink, OutputExcerpt,
    OutputSnapshot, PreparedExecRequest, ResolvedShell, ResourceStatus, ShellExecutor,
    ShutdownOutcome, StreamCaptureReport, StreamStop, MAX_SHELL_TIMEOUT_S,
};

/// How the shell was selected for resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellSelection<'a> {
    /// No explicit selection: discovery over the supplied
    /// environment's `PATH` (Bash preferred, sh fallback).
    Auto,
    /// An explicit selection: a dialect name (`"bash"`, `"sh"`,
    /// `"pwsh"`, …) or an absolute path to an executable whose
    /// file name names the dialect. An explicit selection is
    /// honoured exactly or refused — never substituted.
    Explicit(&'a str),
}

fn env_value<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    env.iter()
        .find(|(k, _)| k.as_os_str() == OsStr::new(name))
        .map(|(_, v)| v.as_os_str())
}

/// Whether **this process** can execute `path` (SE2a.2
/// correction B5): the file must exist, be a regular file, and
/// pass `access(2)` with `X_OK`. Permission bits alone are not
/// sufficient evidence — they say nothing about ownership, ACLs
/// or mount flags (a root-owned mode-0100 file carries an
/// execute bit yet returns EACCES for an unprivileged process),
/// so the kernel's own accessibility answer is used.
fn is_executable_file(path: &Path) -> bool {
    let is_file = match std::fs::metadata(path) {
        Ok(md) => md.is_file(),
        Err(_) => false,
    };
    if !is_file {
        return false;
    }
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let rc = unsafe { libc::access(c_path.as_ptr(), libc::X_OK) };
    rc == 0
}

/// Search `path_env` for `name` in order. Empty and relative PATH
/// entries are skipped (a relative entry would make the result
/// depend on the caller's cwd, which a pinned resolution must not
/// do). The returned path is the entry joined with `name`,
/// exactly as it would be invoked — deliberately **not**
/// canonicalised, so a symlink whose name carries the dialect
/// (e.g. `sh` → bash) keeps its invocation identity.
fn search_path(path_env: Option<&OsStr>, name: &str) -> Option<PathBuf> {
    let path_env = path_env?;
    for entry in std::env::split_paths(&OsString::from(path_env)) {
        if entry.as_os_str().is_empty() || !entry.is_absolute() {
            continue;
        }
        let candidate = entry.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn dialect_for_file_name(name: &OsStr) -> Option<ExecDialect> {
    match name.to_str()? {
        "bash" => Some(ExecDialect::Bash),
        "sh" => Some(ExecDialect::Sh),
        _ => None,
    }
}

fn unsupported_explicit(name: &str) -> String {
    if matches!(name, "pwsh" | "powershell7" | "powershell" | "PowerShell7") {
        return "explicit shell selection 'powershell7' is refused on Unix in this slice: \
                PowerShell 7 transport is assigned to SE2b and is never silently substituted"
            .to_string();
    }
    if matches!(name, "powershell5.1" | "powershell51" | "windows-powershell") {
        return "explicit PowerShell 5.1 execution selection is refused: PowerShell 5.1 is a \
                deferred, generation-only dialect and is never silently substituted"
            .to_string();
    }
    format!(
        "explicit shell selection '{name}' is not a supported Unix execution dialect \
         (supported: bash, sh); refusing rather than substituting another shell"
    )
}

/// Resolve a shell selection against the supplied environment
/// into the pinned [`ResolvedShell`]. The environment is the
/// selected host/session environment carried by the caller (the
/// `ExecScope` source); this function never reads the process
/// environment and never canonicalises the result.
pub fn resolve_unix_shell(
    selection: ShellSelection<'_>,
    env: &[(OsString, OsString)],
) -> Result<ResolvedShell, String> {
    let path_env = env_value(env, "PATH");
    match selection {
        ShellSelection::Explicit(raw) => {
            if raw.is_empty() {
                return Err("explicit shell selection is empty; refusing".to_string());
            }
            if raw.contains('/') {
                let path = PathBuf::from(raw);
                if !path.is_absolute() {
                    return Err(format!(
                        "explicit shell path '{raw}' is not absolute; refusing a \
                         working-directory-dependent resolution"
                    ));
                }
                let Some(file_name) = path.file_name() else {
                    return Err(format!(
                        "explicit shell path '{raw}' has no file name; refusing"
                    ));
                };
                if matches!(
                    file_name.to_str(),
                    Some("pwsh" | "powershell" | "powershell7")
                ) {
                    return Err(unsupported_explicit("powershell7"));
                }
                let Some(dialect) = dialect_for_file_name(file_name) else {
                    return Err(unsupported_explicit(
                        &file_name.to_string_lossy(),
                    ));
                };
                if !is_executable_file(&path) {
                    return Err(format!(
                        "explicit shell executable '{raw}' does not exist or is not executable; refusing"
                    ));
                }
                return Ok(ResolvedShell {
                    dialect,
                    executable: path,
                });
            }
            match raw {
                "bash" | "sh" => {
                    let dialect = if raw == "bash" {
                        ExecDialect::Bash
                    } else {
                        ExecDialect::Sh
                    };
                    match search_path(path_env, raw) {
                        Some(executable) => Ok(ResolvedShell { dialect, executable }),
                        None => Err(format!(
                            "explicit shell selection '{raw}' was not found as an executable \
                             in the selected environment's PATH; refusing rather than substituting"
                        )),
                    }
                }
                other => Err(unsupported_explicit(other)),
            }
        }
        ShellSelection::Auto => {
            if let Some(executable) = search_path(path_env, "bash") {
                return Ok(ResolvedShell {
                    dialect: ExecDialect::Bash,
                    executable,
                });
            }
            if let Some(executable) = search_path(path_env, "sh") {
                return Ok(ResolvedShell {
                    dialect: ExecDialect::Sh,
                    executable,
                });
            }
            Err(
                "no supported Unix shell found in the selected environment's PATH \
                 (bash preferred, sh fallback); refusing"
                    .to_string(),
            )
        }
    }
}

/// The invocation arguments for one command under `dialect`
/// (excluding argv[0], which the supervisor sets to the pinned
/// executable): `-c -- <command> gev-exec`. The `--` terminates
/// invocation option parsing for both Bash and sh, so the
/// command text is the single argument taken as the command
/// string regardless of a leading `-`/`+`, and the trailing
/// operand is the shell's `$0` for the command — the command
/// text is never shifted into that role, and `gev-exec` is never
/// shifted into the command-string role.
pub fn invocation_args(dialect: ExecDialect, command: &str) -> Vec<OsString> {
    let mut args: Vec<OsString> = match dialect {
        ExecDialect::Bash => vec![OsString::from("--noprofile"), OsString::from("--norc")],
        ExecDialect::Sh => Vec::new(),
        ExecDialect::PowerShell7 => Vec::new(),
    };
    args.push(OsString::from("-c"));
    args.push(OsString::from("--"));
    args.push(OsString::from(command));
    args.push(OsString::from("gev-exec"));
    args
}

/// Recheck the pinned executable (exists, is a file, executable)
/// and cwd (absolute, exists, is a directory). Existence/access
/// only — this cannot and does not prove file identity.
fn recheck_pinned(req: &PreparedExecRequest) -> Result<(), String> {
    let executable = &req.shell.executable;
    if !executable.is_absolute() {
        return Err(format!(
            "pinned shell executable '{}' is not absolute; refusing to re-resolve it",
            executable.display()
        ));
    }
    if !is_executable_file(executable) {
        return Err(format!(
            "pinned shell executable '{}' does not exist or is not executable",
            executable.display()
        ));
    }
    if !req.cwd.is_absolute() {
        return Err(format!(
            "pinned working directory '{}' is not absolute; refusing to fall back to an ancestor",
            req.cwd.display()
        ));
    }
    if !req.cwd.is_dir() {
        return Err(format!(
            "pinned working directory '{}' does not exist or is not a directory",
            req.cwd.display()
        ));
    }
    Ok(())
}

/// Validate a directly constructed prepared environment
/// (SE2a.3 spec §5): every name must be nonempty and free of
/// `=` and NUL, every value free of NUL, and no two names may
/// collide under the platform's comparison
/// ([`env_names_equal`] — case-insensitive on Windows, exact on
/// Unix). Session preparation canonicalises its environments,
/// so a violation here means the request was constructed
/// outside preparation. Failures are content-free: they name
/// the entry index and the defect class, never a name or value.
pub fn validate_prepared_env(env: &[(OsString, OsString)]) -> Result<(), String> {
    for (i, (name, value)) in env.iter().enumerate() {
        let name_bytes = name.as_os_str().as_bytes();
        if name_bytes.is_empty() {
            return Err(format!(
                "prepared environment entry {i} has an empty name; refusing before spawn"
            ));
        }
        if name_bytes.contains(&b'=') || name_bytes.contains(&0) {
            return Err(format!(
                "prepared environment entry {i} has an unrepresentable name; refusing before spawn"
            ));
        }
        if value.as_os_str().as_bytes().contains(&0) {
            return Err(format!(
                "prepared environment entry {i} has an unrepresentable value; refusing before spawn"
            ));
        }
        for (j, (other, _)) in env.iter().enumerate().skip(i + 1) {
            if env_names_equal(name, other) {
                return Err(format!(
                    "prepared environment entries {i} and {j} duplicate a name under the \
                     platform comparison; refusing before spawn"
                ));
            }
        }
    }
    Ok(())
}

/// Translate a prepared request into the supervisor's spec.
/// Every pinned field is carried through unchanged; translation
/// failures are proven pre-exec failures (the caller maps them to
/// `ExecOutcome::SpawnFailed`, the only safely retryable outcome).
pub fn spec_from_prepared(req: &PreparedExecRequest) -> Result<UnixProcessSpec, String> {
    validate_prepared_env(&req.env)?;
    match req.shell.dialect {
        ExecDialect::Bash | ExecDialect::Sh => {}
        ExecDialect::PowerShell7 => {
            return Err(
                "PowerShell 7 transport is not available in the Unix executor (assigned to \
                 SE2b); refusing rather than substituting another shell"
                    .to_string(),
            );
        }
    }
    if req.command.is_empty() {
        return Err("command is empty; refusing".to_string());
    }
    if req.command.contains('\0') {
        return Err("command contains NUL; refusing".to_string());
    }
    if req.timeout.is_zero() {
        return Err("prepared timeout is zero; outside the effective request domain".to_string());
    }
    if req.timeout.as_secs() > MAX_SHELL_TIMEOUT_S
        || (req.timeout.as_secs() == MAX_SHELL_TIMEOUT_S && req.timeout.subsec_nanos() > 0)
    {
        return Err(format!(
            "prepared timeout {:?} exceeds the {} s ceiling; preparation must clamp and report, \
             never pass an out-of-domain timeout to the executor",
            req.timeout, MAX_SHELL_TIMEOUT_S
        ));
    }
    recheck_pinned(req)?;
    let args = invocation_args(req.shell.dialect, &req.command);
    // Early transport-capacity check on the exact representation
    // (the supervisor re-checks the identical strings pre-fork).
    {
        let mut argv: Vec<&[u8]> = Vec::with_capacity(args.len() + 1);
        argv.push(req.shell.executable.as_os_str().as_bytes());
        argv.extend(args.iter().map(|a| a.as_bytes()));
        let env_joined: Vec<Vec<u8>> = req
            .env
            .iter()
            .map(|(k, v)| {
                let mut joined = Vec::with_capacity(k.len() + 1 + v.len());
                joined.extend_from_slice(k.as_bytes());
                joined.push(b'=');
                joined.extend_from_slice(v.as_bytes());
                joined
            })
            .collect();
        let env_refs: Vec<&[u8]> = env_joined.iter().map(|e| e.as_slice()).collect();
        if let Some(reason) = transport_size_error(&argv, &env_refs) {
            return Err(reason);
        }
    }
    Ok(UnixProcessSpec {
        execution_id: req.execution_id,
        executable: req.shell.executable.clone(),
        args,
        cwd: req.cwd.clone(),
        env: req.env.clone(),
        timeout: req.timeout,
        timeout_clamped: req.timeout_clamped,
    })
}

/// Execute one prepared request through the SE2a.1 supervisor.
/// Translation/recheck failures return `SpawnFailed` (provably
/// never ran); once the supervisor forks, its own outcome
/// taxonomy applies unchanged (a genuine shell exit — including
/// 127 — stays `Exited`, a pre-exec handshake failure stays
/// `SpawnFailed`, and state that cannot be established stays
/// `Uncertain`). Exactly one execution attempt is made: no
/// retries, no alternate shell.
pub fn execute_prepared<F>(
    req: &PreparedExecRequest,
    control: ExecControl,
    on_output: F,
) -> ExecResult
where
    F: FnMut(&[u8]),
{
    let started = Instant::now();
    let failed = |reason: String| ExecResult {
        execution_id: req.execution_id,
        outcome: ExecOutcome::SpawnFailed(reason),
        duration: started.elapsed(),
        timeout_clamped: req.timeout_clamped,
        output: OutputExcerpt::empty(),
        redactions: 0,
        cleanup: CleanupStatus::Complete,
        custody_id: None,
        stream: None,
    };
    if control.is_cancelled() {
        return ExecResult {
            execution_id: req.execution_id,
            outcome: ExecOutcome::Cancelled,
            duration: started.elapsed(),
            timeout_clamped: req.timeout_clamped,
            output: OutputExcerpt::empty(),
            redactions: 0,
            cleanup: CleanupStatus::Complete,
            custody_id: None,
            stream: None,
        };
    }
    match spec_from_prepared(req) {
        Ok(spec) => execute_process(spec, control, on_output),
        Err(reason) => failed(reason),
    }
}

/// The product of the SE2a.3 preparation helper (§5): a
/// resolved shell and the canonical prepared child environment,
/// produced together so the two are always checked against the
/// same inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedShellEnv {
    pub shell: ResolvedShell,
    pub env: Vec<(OsString, OsString)>,
}

/// Preparation helper for future hosts (SE2a.3 spec §5),
/// exposed **unattached**: no host in this slice calls it. It
/// builds the child environment under the J-1/SE2a.3 policy
/// from the host's environment source and resolves the shell
/// against *that prepared environment* — so the PATH used for
/// resolution is exactly the PATH the child receives, and the
/// resolved shell is validated together with the environment
/// it will run with. A host enabling execution later must
/// still pass the §5 enablement gates (descriptor audit,
/// foreign-reaper exclusion, barrier/shutdown handling,
/// dispatch/recording flow) — this helper discharges none of
/// them.
pub fn prepare_shell_and_env(
    selection: ShellSelection<'_>,
    source_env: &[(OsString, OsString)],
    credential_vars: &[OsString],
    additions: &[(&str, &str)],
) -> Result<PreparedShellEnv, String> {
    let env = build_child_environment(source_env, credential_vars, additions);
    let shell = resolve_unix_shell(selection, &env)?;
    Ok(PreparedShellEnv { shell, env })
}

fn stream_report(drain: &DrainReport) -> StreamCaptureReport {
    StreamCaptureReport {
        drain_handed_bytes: drain.handed_to_consumer,
        drain_discarded_observed_bytes: drain.discarded_observed,
        eof_reached: drain.eof_reached,
        stop: match drain.stop {
            DrainStop::Eof => StreamStop::Eof,
            DrainStop::Cap => StreamStop::Cap,
            DrainStop::Deadline => StreamStop::Deadline,
            DrainStop::ReadError => StreamStop::ReadError,
        },
        unobserved_remaining_possible: drain.unobserved_remaining_possible,
        complete: drain.is_complete(),
    }
}

/// Minimum interval between published progress snapshots.
pub const SNAPSHOT_MIN_INTERVAL: Duration = Duration::from_millis(100);
/// Minimum new raw output bytes before another snapshot is published.
pub const SNAPSHOT_MIN_NEW_BYTES: usize = 4096;

/// Removes the per-dispatch mailbox on every return/unwind path once
/// execution finishes.
struct ProgressMailboxGuard {
    map: Arc<Mutex<HashMap<DispatchId, Arc<Mutex<Option<OutputSnapshot>>>>>>,
    dispatch_id: DispatchId,
}

impl Drop for ProgressMailboxGuard {
    fn drop(&mut self) {
        self.map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.dispatch_id);
    }
}

/// The integrating Unix executor (SE2a.3): implements the SE1
/// [`ShellExecutor`] contract over the accepted supervisor,
/// the bounded collector, the progress mailbox and the custody
/// registry. Not attached by any host in this slice.
///
/// Progress: the supervisor callback only pushes a bounded
/// chunk into the collector and publishes a coalesced snapshot
/// to a bounded (single-slot, replaceable) mailbox keyed by the
/// globally unique [`DispatchId`], throttled to at most one
/// snapshot per [`SNAPSHOT_MIN_INTERVAL`] and only after at least
/// [`SNAPSHOT_MIN_NEW_BYTES`] new raw output. Arbitrary
/// `ExecutionSink` code never runs on the supervisor/worker
/// thread, and no forwarding thread exists. The Session pulls
/// snapshots via `take_progress` and forwards them through its
/// redaction boundary on `poll()`. The `sink` argument of
/// `execute` is therefore deliberately not called by this
/// executor.
pub struct UnixShellExecutor {
    registry: CustodyRegistry,
    mailboxes: Arc<Mutex<HashMap<DispatchId, Arc<Mutex<Option<OutputSnapshot>>>>>>,
}

impl UnixShellExecutor {
    pub fn new() -> UnixShellExecutor {
        UnixShellExecutor::with_registry(CustodyRegistry::new())
    }

    pub fn with_registry(registry: CustodyRegistry) -> UnixShellExecutor {
        UnixShellExecutor {
            registry,
            mailboxes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Construct a fresh executor whose registry instance is bound once as
    /// an embedded host core. This process route owns a single instance;
    /// there is no process-global Unix registry.
    pub fn for_embedded_host() -> Result<UnixShellExecutor, String> {
        let registry = CustodyRegistry::new().for_embedded_host()?;
        Ok(UnixShellExecutor::with_registry(registry))
    }

    /// All ownership rows, including exceptional diagnostics sharing a
    /// dispatch and charged rows whose barrier report has expired.
    pub fn resources(&self) -> Vec<ResourceStatus> {
        self.registry.resources()
    }

    /// Read-only live deposit-authority fence view for host reporting;
    /// `Err` means accounting is unresolved and must not be treated as zero.
    pub fn pending_deposit_authorities(&self) -> Result<usize, String> {
        self.registry.pending_deposit_authorities()
    }

    /// A handle to this executor's custody registry. The
    /// registry outlives this facade while entries remain.
    pub fn registry(&self) -> CustodyRegistry {
        self.registry.clone()
    }
}

impl Default for UnixShellExecutor {
    fn default() -> UnixShellExecutor {
        UnixShellExecutor::new()
    }
}

impl ShellExecutor for UnixShellExecutor {
    fn execute(
        &self,
        req: PreparedExecRequest,
        control: ExecControl,
        _sink: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        let started = Instant::now();
        let failed = |reason: String| ExecResult {
            execution_id: req.execution_id,
            outcome: ExecOutcome::SpawnFailed(reason),
            duration: started.elapsed(),
            timeout_clamped: req.timeout_clamped,
            output: OutputExcerpt::empty(),
            redactions: 0,
            cleanup: CleanupStatus::Complete,
            custody_id: None,
            stream: None,
        };
        if control.is_cancelled() {
            let mut r = failed(String::new());
            r.outcome = ExecOutcome::Cancelled;
            return r;
        }
        // Translation and rechecks are pre-fork; a reservation
        // is only taken once the request is executable, and is
        // always taken before the fork (inside
        // execute_process_registered).
        let spec = match spec_from_prepared(&req) {
            Ok(spec) => spec,
            Err(reason) => return failed(reason),
        };
        let reservation = match self
            .registry
            .reserve(req.dispatch_id, req.execution_id, control.clone())
        {
            Ok(reservation) => reservation,
            Err(reason) => return failed(reason),
        };
        let collector = Arc::new(Mutex::new(BoundedCollector::with_redaction_and_spill(
            req.output_limits,
            req.redaction.secrets(),
            req.redaction.spill(),
        )));
        let mailbox: Arc<Mutex<Option<OutputSnapshot>>> = Arc::new(Mutex::new(None));
        self.mailboxes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(req.dispatch_id, mailbox.clone());
        let _mailbox_guard = ProgressMailboxGuard {
            map: self.mailboxes.clone(),
            dispatch_id: req.dispatch_id,
        };
        let cb_collector = collector.clone();
        let cb_mailbox = mailbox.clone();
        let mut last_snapshot_at: Option<Instant> = None;
        let mut last_snapshot_raw = 0usize;
        let (mut result, drain) = execute_process_registered(
            spec,
            control,
            move |chunk: &[u8]| {
                // Supervisor-thread callback contract (spec §4):
                // push a bounded chunk and publish a throttled,
                // coalesced snapshot to the bounded mailbox.
                // Nothing else — no sink, no I/O, no host code.
                let snapshot = {
                    let mut c = cb_collector.lock().unwrap_or_else(|e| e.into_inner());
                    c.push(chunk);
                    let raw = c.raw_bytes_observed();
                    if raw.saturating_sub(last_snapshot_raw) >= SNAPSHOT_MIN_NEW_BYTES
                        && last_snapshot_at
                            .map_or(true, |at| at.elapsed() >= SNAPSHOT_MIN_INTERVAL)
                    {
                        last_snapshot_at = Some(Instant::now());
                        last_snapshot_raw = raw;
                        Some(c.progress_snapshot())
                    } else {
                        None
                    }
                };
                if let Some(snapshot) = snapshot {
                    test_seams::PROGRESS_SNAPSHOTS_PUBLISHED
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if let Ok(mut slot) = cb_mailbox.try_lock() {
                        *slot = Some(snapshot);
                    }
                }
            },
            reservation,
        );
        drop(_mailbox_guard);
        let collector = match Arc::try_unwrap(collector) {
            Ok(mutex) => mutex.into_inner().unwrap_or_else(|e| e.into_inner()),
            Err(arc) => {
                // A callback clone cannot outlive the call
                // (execute_process_registered has returned), so
                // this is unreachable; fall back to an empty
                // excerpt rather than panicking in an executor.
                let _ = arc;
                BoundedCollector::new(req.output_limits)
            }
        };
        let (excerpt, redactions) = collector.finish_with_redactions();
        result.output = excerpt;
        result.redactions = redactions;
        result.stream = drain.as_ref().map(stream_report);
        result
    }

    fn custody_status(&self, id: CustodyId) -> Option<CustodyReport> {
        self.registry.status(id)
    }

    fn custody_status_for_dispatch(&self, dispatch: DispatchId) -> Option<CustodyReport> {
        self.registry.status_for_dispatch(dispatch)
    }

    fn outstanding_custody(&self) -> Vec<CustodyReport> {
        self.registry.outstanding()
    }

    fn shutdown(&self, deadline: Duration) -> ShutdownOutcome {
        self.registry.shutdown(deadline)
    }

    fn abandon_custody(&self, id: CustodyId) -> Option<CustodyReport> {
        self.registry.abandon(id)
    }

    fn acknowledge_custody(&self, id: CustodyId) {
        self.registry.acknowledge(id);
    }

    fn take_progress(&self, dispatch: DispatchId) -> Option<OutputSnapshot> {
        let mailbox = self
            .mailboxes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&dispatch)
            .cloned()?;
        let snapshot = mailbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::{ExecutionId, OutputLimits, RedactionConfig};
    use std::os::unix::fs::PermissionsExt as _;

    fn env_with_path(path: &str) -> Vec<(OsString, OsString)> {
        vec![(OsString::from("PATH"), OsString::from(path))]
    }

    fn make_executable(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn make_non_executable(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, b"not a program\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        path
    }

    fn prepared(command: &str) -> PreparedExecRequest {
        PreparedExecRequest {
            execution_id: ExecutionId(42),
            dispatch_id: DispatchId::mint(),
            command: command.to_string(),
            shell: ResolvedShell {
                dialect: ExecDialect::Bash,
                executable: PathBuf::from("/bin/bash"),
            },
            cwd: PathBuf::from("/tmp"),
            env: env_with_path("/usr/bin:/bin"),
            timeout: std::time::Duration::from_secs(120),
            timeout_clamped: false,
            output_limits: OutputLimits::default(),
            redaction: RedactionConfig::default(),
        }
    }

    #[test]
    fn resolver_explicit_names_paths_and_refusals() {
        let dir = crate::temp::TestDir::new("se2a2-resolver");
        let bash = make_executable(dir.path(), "bash");
        let env = env_with_path(&dir.path().to_string_lossy());

        let resolved = resolve_unix_shell(ShellSelection::Explicit("bash"), &env).unwrap();
        assert_eq!(resolved.dialect, ExecDialect::Bash);
        assert_eq!(resolved.executable, bash);

        let by_path =
            resolve_unix_shell(ShellSelection::Explicit(bash.to_str().unwrap()), &env).unwrap();
        assert_eq!(by_path, resolved);

        // Explicit unsupported selections refuse; nothing substitutes.
        for name in ["pwsh", "powershell7", "powershell", "powershell5.1", "zsh", "fish"] {
            let err = resolve_unix_shell(ShellSelection::Explicit(name), &env)
                .expect_err("unsupported explicit selection must refuse");
            assert!(err.contains("refus"), "{name}: {err}");
        }
        // Explicit missing name refuses rather than falling back.
        let missing = resolve_unix_shell(ShellSelection::Explicit("sh"), &env)
            .expect_err("explicit sh with no sh in PATH must refuse");
        assert!(missing.contains("refusing"), "{missing}");
        // Relative explicit path refuses.
        assert!(resolve_unix_shell(ShellSelection::Explicit("bin/bash"), &env).is_err());
        assert!(resolve_unix_shell(ShellSelection::Explicit(""), &env).is_err());
    }

    #[test]
    fn resolver_path_ordering_skips_and_discovery_fallback() {
        let first = crate::temp::TestDir::new("se2a2-first");
        let second = crate::temp::TestDir::new("se2a2-second");
        make_non_executable(first.path(), "bash");
        let bash2 = make_executable(second.path(), "bash");
        let sh2 = make_executable(second.path(), "sh");
        let path = format!(
            ":relative:{}:{}",
            first.path().display(),
            second.path().display()
        );
        let env = env_with_path(&path);
        // Non-executable candidate in the earlier entry is skipped;
        // empty/relative entries are ignored; order is respected.
        let auto = resolve_unix_shell(ShellSelection::Auto, &env).unwrap();
        assert_eq!(auto.dialect, ExecDialect::Bash);
        assert_eq!(auto.executable, bash2);

        // Without bash anywhere, discovery falls back to sh.
        let third = crate::temp::TestDir::new("se2a2-third");
        let _ = sh2;
        let sh3 = make_executable(third.path(), "sh");
        let env = env_with_path(&third.path().to_string_lossy());
        let auto = resolve_unix_shell(ShellSelection::Auto, &env).unwrap();
        assert_eq!(auto.dialect, ExecDialect::Sh);
        assert_eq!(auto.executable, sh3);

        // Nothing usable: refusal, not a guess.
        let empty = crate::temp::TestDir::new("se2a2-empty");
        let env = env_with_path(&empty.path().to_string_lossy());
        assert!(resolve_unix_shell(ShellSelection::Auto, &env).is_err());
        let env = vec![];
        assert!(resolve_unix_shell(ShellSelection::Auto, &env).is_err());
    }

    #[test]
    fn resolver_preserves_symlink_invocation_identity() {
        let dir = crate::temp::TestDir::new("se2a2-symlink");
        let real = make_executable(dir.path(), "bash");
        let link = dir.path().join("sh");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let env = env_with_path(&dir.path().to_string_lossy());
        let resolved = resolve_unix_shell(ShellSelection::Explicit("sh"), &env).unwrap();
        assert_eq!(resolved.dialect, ExecDialect::Sh, "invoked as sh, dialect is sh");
        assert_eq!(resolved.executable, link, "path is not canonicalised away");
    }

    #[test]
    fn translation_carries_pinned_fields_and_invocation_shape() {
        let req = prepared("echo \"$HOME\" && printf 'x y'");
        let spec = spec_from_prepared(&req).unwrap();
        assert_eq!(spec.execution_id, ExecutionId(42));
        assert_eq!(spec.executable, PathBuf::from("/bin/bash"));
        assert_eq!(spec.cwd, PathBuf::from("/tmp"));
        assert_eq!(spec.env, req.env);
        assert_eq!(spec.timeout, req.timeout);
        assert!(!spec.timeout_clamped);
        assert_eq!(
            spec.args,
            vec![
                OsString::from("--noprofile"),
                OsString::from("--norc"),
                OsString::from("-c"),
                OsString::from("--"),
                OsString::from("echo \"$HOME\" && printf 'x y'"),
                OsString::from("gev-exec"),
            ],
            "command text is one argument after `-c --`"
        );
        let sh_req = PreparedExecRequest {
            shell: ResolvedShell {
                dialect: ExecDialect::Sh,
                executable: PathBuf::from("/bin/sh"),
            },
            ..prepared("true")
        };
        let spec = spec_from_prepared(&sh_req).unwrap();
        assert_eq!(
            spec.args,
            vec![
                OsString::from("-c"),
                OsString::from("--"),
                OsString::from("true"),
                OsString::from("gev-exec"),
            ],
            "sh uses the same `-c -- <command> gev-exec` shape"
        );
    }

    #[test]
    fn translation_rejects_out_of_domain_and_unpinned_requests() {
        // PowerShell dialect refuses on the Unix transport.
        let pwsh = PreparedExecRequest {
            shell: ResolvedShell {
                dialect: ExecDialect::PowerShell7,
                executable: PathBuf::from("/usr/bin/pwsh"),
            },
            ..prepared("true")
        };
        assert!(spec_from_prepared(&pwsh).unwrap_err().contains("SE2b"));

        // Missing executable / missing cwd / relative pins refuse.
        let missing_exe = PreparedExecRequest {
            shell: ResolvedShell {
                dialect: ExecDialect::Bash,
                executable: PathBuf::from("/definitely/not/here/bash"),
            },
            ..prepared("true")
        };
        assert!(spec_from_prepared(&missing_exe).is_err());
        let missing_cwd = PreparedExecRequest {
            cwd: PathBuf::from("/definitely/not/here"),
            ..prepared("true")
        };
        assert!(spec_from_prepared(&missing_cwd).is_err());
        let relative_cwd = PreparedExecRequest {
            cwd: PathBuf::from("relative/dir"),
            ..prepared("true")
        };
        assert!(spec_from_prepared(&relative_cwd).is_err());

        // Timeout domain: zero and over-ceiling refuse; the clamped
        // ceiling itself is in domain.
        let zero = PreparedExecRequest {
            timeout: std::time::Duration::ZERO,
            ..prepared("true")
        };
        assert!(spec_from_prepared(&zero).is_err());
        let over = PreparedExecRequest {
            timeout: std::time::Duration::from_secs(MAX_SHELL_TIMEOUT_S + 1),
            ..prepared("true")
        };
        assert!(spec_from_prepared(&over).is_err());
        let at_ceiling = PreparedExecRequest {
            timeout: std::time::Duration::from_secs(MAX_SHELL_TIMEOUT_S),
            timeout_clamped: true,
            ..prepared("true")
        };
        assert!(spec_from_prepared(&at_ceiling).is_ok());

        // NUL in the command refuses without echoing content.
        let nul = prepared("echo a\0SECRET");
        let err = spec_from_prepared(&nul).unwrap_err();
        assert!(err.contains("NUL"), "{err}");
        assert!(!err.contains("SECRET"), "error must not leak content: {err}");
    }

    #[test]
    fn transport_size_boundaries_are_enforced_before_spawn() {
        // Per-string: a single string at the limit fits; one byte
        // over refuses. (The command source ceiling of 128 KiB is
        // a separate parse-time bound; this is transport capacity.)
        let at_limit = "a".repeat(super::super::unix::MAX_ARG_STRING_BYTES - 1);
        let argv: Vec<&[u8]> = vec![at_limit.as_bytes()];
        assert!(transport_size_error(&argv, &[]).is_none());
        let over_limit = "a".repeat(super::super::unix::MAX_ARG_STRING_BYTES);
        let argv: Vec<&[u8]> = vec![over_limit.as_bytes()];
        let err = transport_size_error(&argv, &[]).expect("over per-string limit");
        assert!(err.contains("per-string"), "{err}");
        assert!(!err.contains(&over_limit[..64]), "error must not leak content");

        // Aggregate: many in-limit strings whose sum exceeds the
        // usable capacity refuse.
        let chunk = "b".repeat(64 * 1024);
        let env: Vec<&[u8]> = (0..64).map(|_| chunk.as_bytes()).collect();
        let err = transport_size_error(&[], &env).expect("over aggregate limit");
        assert!(err.contains("aggregate") || err.contains("usable"), "{err}");
    }
}

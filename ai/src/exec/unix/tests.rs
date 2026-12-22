use super::*;

// ---- SE2a.3 final-drain accounting (direct, prefilled pipes) ----

/// The drain tests share pipe/descriptor state only with
/// each other; serialise them among themselves so fd-number
/// reuse can never cross-contaminate two drains.
fn drain_serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn drain_collect(read: Fd) -> (Vec<u8>, DrainReport) {
    drain_collect_inner(read, true)
}

fn drain_collect_inner(read: Fd, nonblock: bool) -> (Vec<u8>, DrainReport) {
    // Production invariant: the supervisor's read ends are
    // nonblocking (SpawnPipes applies set_nonblock); the
    // drain's bounded-wait logic relies on it. Mirror it
    // here — a blocking fd would hang the drain's first
    // read past its deadline. (The read-error test passes
    // nonblock=false: its descriptor is already closed, so
    // setting flags on it would fail before the drain's
    // own read error can be observed.)
    if nonblock {
        set_nonblock(read.raw()).expect("read end nonblocking");
    }
    let mut got: Vec<u8> = Vec::new();
    let mut consumer = |chunk: &[u8]| got.extend_from_slice(chunk);
    let mut reader = OutputReader {
        fd: Some(read),
        eof: false,
        capture_failed: false,
        error: None,
        consumer: &mut consumer,
        drain_report: None,
    };
    reader.final_drain();
    let report = reader.drain_report.expect("drain report recorded");
    drop(reader);
    (got, report)
}

#[test]
fn final_drain_reports_complete_on_clean_eof() {
    let _g = drain_serial();
    let (read, write) = make_pipe().expect("pipe");
    let bytes = b"drain-eof-bytes";
    let n = unsafe { libc::write(write.raw(), bytes.as_ptr().cast(), bytes.len()) };
    assert_eq!(n, bytes.len() as isize);
    drop(write);
    let (got, report) = drain_collect(read);
    assert_eq!(got, bytes);
    assert_eq!(report.handed_to_consumer, bytes.len());
    assert_eq!(report.discarded_observed, 0);
    assert!(report.eof_reached);
    assert_eq!(report.stop, DrainStop::Eof);
    assert!(!report.unobserved_remaining_possible);
    assert!(report.is_complete());
}

#[test]
fn final_drain_reports_deadline_when_writer_holds_pipe_open() {
    let _g = drain_serial();
    let (read, write) = make_pipe().expect("pipe");
    let started = Instant::now();
    let (got, report) = drain_collect(read);
    let elapsed = started.elapsed();
    drop(write);
    assert!(got.is_empty());
    assert_eq!(report.stop, DrainStop::Deadline);
    assert!(!report.eof_reached);
    assert!(report.unobserved_remaining_possible);
    assert!(!report.is_complete());
    // The drain is bounded by FINAL_DRAIN_BOUND (100 ms);
    // allow generous scheduling slack, but it must terminate.
    assert!(elapsed < Duration::from_secs(5), "elapsed {elapsed:?}");
}

#[test]
fn final_drain_cap_counts_handed_and_observed_discarded() {
    let _g = drain_serial();
    let (read, write) = make_pipe().expect("pipe");
    // A writer thread keeps the pipe full well past the cap.
    // It starts before the drain and fills the pipe first
    // (the written counter reaching the pipe's capacity
    // means the writer is blocked on a full pipe), so the
    // drain's 100 ms bound is spent transferring, not
    // waiting for a cold writer thread to be scheduled.
    let written_counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let writer = {
        let written_counter = written_counter.clone();
        std::thread::spawn(move || {
            let chunk = [b'x'; 65536];
            let mut written = 0usize;
            while written < FINAL_DRAIN_MAX_BYTES * 2 {
                let n = unsafe {
                    libc::write(write.raw(), chunk.as_ptr().cast(), chunk.len())
                };
                if n <= 0 {
                    break;
                }
                written += n as usize;
                written_counter.store(written, std::sync::atomic::Ordering::SeqCst);
            }
            drop(write);
        })
    };
    let fill_deadline = Instant::now() + Duration::from_secs(10);
    while written_counter.load(std::sync::atomic::Ordering::SeqCst) < 65536 {
        assert!(Instant::now() < fill_deadline, "writer fills the pipe");
        std::thread::sleep(Duration::from_millis(1));
    }
    let (got, report) = drain_collect(read);
    let _ = writer.join();
    assert_eq!(got.len(), FINAL_DRAIN_MAX_BYTES);
    assert_eq!(report.handed_to_consumer, FINAL_DRAIN_MAX_BYTES);
    assert_eq!(report.stop, DrainStop::Cap);
    // The writer still had ~1 MiB to write when the cap
    // stopped the drain: unobserved output remains possible.
    // (discarded_observed counts only a chunk remainder that
    // straddles the cap; with a chunk-aligned cap it is 0 —
    // the counts are lower bounds, never totals.)
    assert!(report.unobserved_remaining_possible);
    assert!(!report.is_complete());
}

#[test]
fn final_drain_reports_read_error() {
    let _g = drain_serial();
    // A directory descriptor: read() on it fails (EISDIR)
    // deterministically, with no closed-fd-number reuse
    // hazard against parallel tests.
    let raw = unsafe {
        libc::open(c"/tmp".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC)
    };
    assert!(raw >= 0, "open /tmp");
    let (got, report) = drain_collect_inner(Fd(raw), false);
    assert!(got.is_empty());
    assert_eq!(report.stop, DrainStop::ReadError);
    assert!(!report.eof_reached);
    assert!(report.unobserved_remaining_possible);
    assert!(!report.is_complete());
}

#[test]
fn read_error_before_final_drain_is_not_reported_as_eof() {
    let _g = drain_serial();
    // Deterministic error-before-final-drain staging: a directory
    // descriptor fails read() with EISDIR during a bounded drain.
    // Taking/reporting the diagnostic must not erase the terminal
    // capture state, so the later final drain reports ReadError
    // (incomplete, lower-bound accounting), never Eof/complete.
    let raw = unsafe {
        libc::open(c"/tmp".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC)
    };
    assert!(raw >= 0, "open /tmp");
    let mut got: Vec<u8> = Vec::new();
    let mut consumer = |chunk: &[u8]| got.extend_from_slice(chunk);
    let mut reader = OutputReader {
        fd: Some(Fd(raw)),
        eof: false,
        capture_failed: false,
        error: None,
        consumer: &mut consumer,
        drain_report: None,
    };
    reader.drain_bounded();
    assert!(reader.take_error().is_some(), "initial read error reported once");
    assert!(reader.take_error().is_none(), "diagnostic was consumed");
    reader.final_drain();
    let report = reader.drain_report.expect("final drain report");
    assert!(got.is_empty());
    assert_eq!(report.stop, DrainStop::ReadError, "{report:?}");
    assert!(!report.eof_reached, "{report:?}");
    assert_eq!(report.handed_to_consumer, 0);
    assert_eq!(report.discarded_observed, 0);
    assert!(report.unobserved_remaining_possible, "{report:?}");
    assert!(!report.is_complete(), "{report:?}");
}

fn write_bytes(fd: &Fd, bytes: &[u8]) {
    let mut written = 0usize;
    while written < bytes.len() {
        let n = unsafe {
            libc::write(
                fd.raw(),
                bytes[written..].as_ptr() as *const libc::c_void,
                bytes.len() - written,
            )
        };
        assert!(n > 0, "handshake fixture write failed");
        written += n as usize;
    }
}

fn write_record(fd: &Fd, record: ChildErrorRecord) {
    let bytes = unsafe {
        std::slice::from_raw_parts(
            &record as *const ChildErrorRecord as *const u8,
            mem::size_of::<ChildErrorRecord>(),
        )
    };
    write_bytes(fd, bytes);
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn stack_derived_aggregate_limit_matches_kernel_rule() {
    // B2-R: one quarter of the stack limit, capped at the
    // kernel's 2 MiB hard cap; RLIM_INFINITY substitutes the
    // 8 MiB default stack bound; zero establishes nothing.
    assert_eq!(stack_derived_aggregate_limit(1024 * 1024), Some(262_144));
    assert_eq!(
        stack_derived_aggregate_limit(8 * 1024 * 1024),
        Some(2_097_152)
    );
    assert_eq!(
        stack_derived_aggregate_limit(1024 * 1024 * 1024),
        Some(2_097_152)
    );
    assert_eq!(
        stack_derived_aggregate_limit(libc::RLIM_INFINITY),
        Some(2_097_152)
    );
    assert_eq!(stack_derived_aggregate_limit(0), None);
}

#[test]
fn reserved_signal_failure_recognition_is_exact() {
    // B3-R: only the recognised reserved-signal failure may
    // be skipped — signal number AND error number must both
    // match. (On non-Linux Unix nothing is recognised.)
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        assert!(is_recognised_reserved_signal_failure(32, libc::EINVAL));
        assert!(is_recognised_reserved_signal_failure(33, libc::EINVAL));
        assert!(!is_recognised_reserved_signal_failure(32, libc::EIO));
        assert!(!is_recognised_reserved_signal_failure(
            libc::SIGTERM,
            libc::EINVAL
        ));
        assert!(!is_recognised_reserved_signal_failure(
            libc::SIGTERM,
            libc::EIO
        ));
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        assert!(!is_recognised_reserved_signal_failure(32, libc::EINVAL));
        assert!(!is_recognised_reserved_signal_failure(
            libc::SIGTERM,
            libc::EIO
        ));
    }
}

#[test]
fn leader_exit_rechecks_pending_spawn_failure_handshake() {
    let (read, write) = make_pipe().expect("pipe");
    set_nonblock(read.raw()).expect("nonblocking handshake read");
    write_record(
        &write,
        ChildErrorRecord {
            stage: STAGE_CHDIR,
            errno: libc::ENOENT,
        },
    );
    drop(write);

    let mut error_read = Some(read);
    let mut handshake = Handshake::Pending;
    let mut record = [0u8; 8];
    let mut record_len = 0usize;
    let cause = resolve_handshake_after_exit(
        &mut error_read,
        &mut handshake,
        &mut record,
        &mut record_len,
    )
    .expect("pending failed handshake must override a natural exit");
    match cause {
        TerminalCause::SpawnFailed(reason) => {
            assert!(reason.contains("chdir failed"), "reason {reason}");
        }
        other => panic!("expected SpawnFailed cause, got {other:?}"),
    }
    assert!(matches!(handshake, Handshake::Failed { .. }));
}

#[test]
fn leader_exit_keeps_natural_exit_after_empty_handshake_eof() {
    let (read, write) = make_pipe().expect("pipe");
    set_nonblock(read.raw()).expect("nonblocking handshake read");
    drop(write);

    let mut error_read = Some(read);
    let mut handshake = Handshake::Pending;
    let mut record = [0u8; 8];
    let mut record_len = 0usize;
    let cause = resolve_handshake_after_exit(
        &mut error_read,
        &mut handshake,
        &mut record,
        &mut record_len,
    );
    assert!(cause.is_none());
    assert!(matches!(handshake, Handshake::Succeeded));
}

#[test]
fn leader_exit_marks_incomplete_handshake_uncertain() {
    let (read, write) = make_pipe().expect("pipe");
    set_nonblock(read.raw()).expect("nonblocking handshake read");
    write_bytes(&write, &[1, 2, 3]);
    drop(write);

    let mut error_read = Some(read);
    let mut handshake = Handshake::Pending;
    let mut record = [0u8; 8];
    let mut record_len = 0usize;
    let cause = resolve_handshake_after_exit(
        &mut error_read,
        &mut handshake,
        &mut record,
        &mut record_len,
    )
    .expect("incomplete handshake must be uncertain");
    match cause {
        TerminalCause::Uncertain(reason) => {
            assert!(
                reason.contains("incomplete spawn handshake record"),
                "reason {reason}"
            );
        }
        other => panic!("expected Uncertain cause, got {other:?}"),
    }
    assert!(matches!(handshake, Handshake::Malformed(_)));
}

#[test]
fn invalid_handshake_records_are_malformed_not_spawn_failed() {
    for (stage, errno) in [(99, libc::ENOENT), (STAGE_CHDIR, 0), (STAGE_EXEC, -1)] {
        let (read, write) = make_pipe().expect("pipe");
        set_nonblock(read.raw()).expect("nonblocking handshake read");
        write_record(&write, ChildErrorRecord { stage, errno });
        drop(write);

        let mut error_read = Some(read);
        let mut handshake = Handshake::Pending;
        let mut record = [0u8; 8];
        let mut record_len = 0usize;
        let cause = resolve_handshake_after_exit(
            &mut error_read,
            &mut handshake,
            &mut record,
            &mut record_len,
        )
        .expect("invalid record must be uncertain, not spawn-failed");
        match cause {
            TerminalCause::Uncertain(reason) => {
                assert!(
                    reason.contains("invalid spawn handshake record"),
                    "reason {reason}"
                );
            }
            other => panic!("expected Uncertain for stage {stage}/errno {errno}, got {other:?}"),
        }
        assert!(matches!(handshake, Handshake::Malformed(_)));
    }
}

#[test]
fn pipe_ends_are_cloexec_and_only_read_ends_nonblocking() {
    // B1: every pipe end must be close-on-exec from creation,
    // and nonblocking mode must be confined to the supervisor
    // read ends — the child's stdout/stderr write end stays
    // blocking.
    let pipes = SpawnPipes::new().expect("pipes");
    for fd in [
        pipes.out_read.raw(),
        pipes.out_write.raw(),
        pipes.err_read.raw(),
        pipes.err_write.raw(),
        pipes.stdin_read.raw(),
    ] {
        let fd_flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert!(fd_flags >= 0 && fd_flags & libc::FD_CLOEXEC != 0, "fd {fd} not CLOEXEC");
        assert!(fd > 2, "fd {fd} not lifted above the standard range");
    }
    for fd in [pipes.out_read.raw(), pipes.err_read.raw()] {
        let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        assert!(fl >= 0 && fl & libc::O_NONBLOCK != 0, "read fd {fd} must be nonblocking");
    }
    let fl = unsafe { libc::fcntl(pipes.out_write.raw(), libc::F_GETFL) };
    assert!(fl >= 0 && fl & libc::O_NONBLOCK == 0, "child output write end must stay blocking");
}

#[test]
fn leader_exit_with_no_record_delivered_classifies_naturally() {
    // SE2a.1-C1, wording corrected in C2: the write end is
    // still held open here (by this test), so EOF never
    // arrives — but a pre-exec failure record is delivered
    // strictly before the child exits, so zero drained record
    // bytes after the exit establish that no failure record
    // was delivered, and the exit classifies naturally.
    let (read, write) = make_pipe().expect("pipe");
    set_nonblock(read.raw()).expect("nonblocking handshake read");

    let mut error_read = Some(read);
    let mut handshake = Handshake::Pending;
    let mut record = [0u8; 8];
    let mut record_len = 0usize;
    let cause = resolve_handshake_after_exit(
        &mut error_read,
        &mut handshake,
        &mut record,
        &mut record_len,
    );
    assert!(cause.is_none(), "expected natural exit, got {cause:?}");
    assert!(matches!(handshake, Handshake::Succeeded));
    drop(write);
}

#[test]
fn leader_exit_with_partial_record_is_uncertain() {
    let (read, write) = make_pipe().expect("pipe");
    set_nonblock(read.raw()).expect("nonblocking handshake read");
    // Half a record: the leader died mid-write.
    let partial = [3u8, 0, 0, 0];
    let n = unsafe {
        libc::write(
            write.raw(),
            partial.as_ptr() as *const libc::c_void,
            partial.len(),
        )
    };
    assert_eq!(n, 4);
    drop(write);

    let mut error_read = Some(read);
    let mut handshake = Handshake::Pending;
    let mut record = [0u8; 8];
    let mut record_len = 0usize;
    let cause = resolve_handshake_after_exit(
        &mut error_read,
        &mut handshake,
        &mut record,
        &mut record_len,
    )
    .expect("partial record must be uncertain");
    match cause {
        TerminalCause::Uncertain(reason) => {
            assert!(
                reason.contains("incomplete spawn handshake record"),
                "reason {reason}"
            );
        }
        other => panic!("expected Uncertain, got {other:?}"),
    }
}

// ---- SE2a.1-C2 custody fixtures and regression tests ----
//
// These drive the actual production cleanup mechanism
// (cleanup_owned_with_budget via OwnedProcess::drop_custody,
// and custody_thread_main via the real spawner) against real
// forked process groups — not replicas of the control flow.

struct GroupFixture {
    leader: i32,
    descendant: i32,
}

/// Fork a session leader with one descendant in its group.
/// The leader reports the descendant pid over a pipe. With
/// `leader_exits`, the leader exits immediately after the
/// report; otherwise it pauses (default TERM disposition).
/// The descendant pauses, optionally ignoring TERM.
fn spawn_group_fixture(leader_exits: bool, descendant_ignores_term: bool) -> GroupFixture {
    let mut fds = [0 as libc::c_int; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0, "fixture pipe");
    // Separate readiness pipe: the descendant's byte must not
    // interleave with the leader's pid report on the same pipe
    // (observed flake: the byte landed inside the 4-byte pid
    // and the parsed "descendant pid" was garbage).
    let mut ready_fds = [0 as libc::c_int; 2];
    assert_eq!(unsafe { libc::pipe(ready_fds.as_mut_ptr()) }, 0, "fixture ready pipe");
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fixture fork");
    if pid == 0 {
        // Leader (async-signal-safe calls only).
        unsafe {
            libc::close(fds[0]);
            libc::close(ready_fds[0]);
            libc::setsid();
            let d = libc::fork();
            if d == 0 {
                // Descendant. Install the TERM disposition
                // first, then report readiness on the separate
                // pipe, so the parent cannot signal the group
                // before the fixture state is established.
                libc::close(fds[1]);
                if descendant_ignores_term {
                    libc::signal(libc::SIGTERM, libc::SIG_IGN);
                }
                let ready = [1u8; 1];
                libc::write(ready_fds[1], ready.as_ptr() as *const libc::c_void, 1);
                loop {
                    libc::pause();
                }
            }
            let bytes = d.to_ne_bytes();
            let mut off = 0usize;
            while off < bytes.len() {
                let n = libc::write(
                    fds[1],
                    bytes[off..].as_ptr() as *const libc::c_void,
                    bytes.len() - off,
                );
                if n <= 0 {
                    break;
                }
                off += n as usize;
            }
            libc::close(fds[1]);
            if leader_exits {
                libc::_exit(0);
            }
            loop {
                libc::pause();
            }
        }
    }
    unsafe { libc::close(fds[1]) };
    let mut buf = [0u8; 4];
    let mut off = 0usize;
    while off < buf.len() {
        let n = unsafe {
            libc::read(fds[0], buf[off..].as_mut_ptr() as *mut libc::c_void, buf.len() - off)
        };
        assert!(n > 0, "fixture leader must report descendant pid");
        off += n as usize;
    }
    // One readiness byte from the descendant (its TERM
    // disposition is installed before it is written).
    unsafe { libc::close(ready_fds[1]) };
    let mut ready = [0u8; 1];
    let n = unsafe { libc::read(ready_fds[0], ready.as_mut_ptr() as *mut libc::c_void, 1) };
    assert_eq!(n, 1, "fixture descendant must report readiness");
    unsafe { libc::close(ready_fds[0]) };
    unsafe { libc::close(fds[0]) };
    GroupFixture {
        leader: pid,
        descendant: i32::from_ne_bytes(buf),
    }
}

fn fixture_pid_alive(pid: i32) -> bool {
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || last_errno() == libc::EPERM
}

fn fixture_wait_dead(pid: i32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !fixture_pid_alive(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Test-side reap probe: AlreadyReaped (ECHILD — the library
/// reaped it), WeReapedIt (it was left as a zombie), or
/// StillRunning.
#[derive(Debug, PartialEq, Eq)]
enum ReapProbe {
    AlreadyReaped,
    WeReapedIt,
    StillRunning,
}

fn fixture_reap_probe(pid: i32) -> ReapProbe {
    let mut status = 0 as libc::c_int;
    let r = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
    if r == pid {
        ReapProbe::WeReapedIt
    } else if r < 0 && last_errno() == libc::ECHILD {
        ReapProbe::AlreadyReaped
    } else {
        ReapProbe::StillRunning
    }
}

fn fixture_cleanup(fx: &GroupFixture) {
    unsafe {
        libc::kill(fx.descendant, libc::SIGKILL);
        libc::kill(fx.leader, libc::SIGKILL);
    }
    let _ = fixture_wait_dead(fx.descendant, Duration::from_secs(2));
    // Reap the leader if it is still our zombie.
    let mut status = 0 as libc::c_int;
    unsafe { libc::waitpid(fx.leader, &mut status, libc::WNOHANG) };
}

/// A spawner that runs the real custody thread and signals its
/// completion over a channel.
fn channel_spawner() -> (
    impl Fn(OwnedProcess) -> io::Result<std::thread::JoinHandle<()>>,
    std::sync::mpsc::Receiver<()>,
) {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let spawner = move |owned: OwnedProcess| {
        let tx = tx.clone();
        std::thread::Builder::new()
            .name("gev-exec-custody-test".to_string())
            .spawn(move || {
                custody_thread_main(owned);
                let _ = tx.send(());
            })
    };
    (spawner, rx)
}

#[test]
fn drop_custody_exited_leader_with_term_ignoring_descendant() {
    // The C1 defect case: the leader has already exited and a
    // TERM-ignoring descendant is alive. The bounded attempt
    // must NOT reap the leader and return (abandoning the
    // descendant); it must transfer with the leader still
    // unreaped, and the transferred sequence must terminate
    // the descendant and reap the leader last.
    let fx = spawn_group_fixture(true, true);
    // The leader is a zombie (exited, unreaped): still "alive"
    // to kill(pid, 0); wait until it has actually exited by
    // observing via the production observer.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match observe_leader(fx.leader) {
            Ok(Some(_)) => break,
            Ok(None) => {
                assert!(Instant::now() < deadline, "fixture leader must exit");
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("fixture leader observation failed: {e}"),
        }
    }
    let mut owned = OwnedProcess::new(fx.leader);
    let (spawner, done) = channel_spawner();
    let outcome = owned.drop_custody(&spawner);
    assert_eq!(outcome, CustodyOutcome::Transferred, "bounded attempt must transfer, not abandon");
    assert!(!owned.reaped, "leader must not be reaped before transfer");
    done.recv_timeout(Duration::from_secs(10))
        .expect("custody thread must finish");
    assert!(
        fixture_wait_dead(fx.descendant, Duration::from_secs(2)),
        "transferred cleanup must terminate the TERM-ignoring descendant"
    );
    assert_eq!(
        fixture_reap_probe(fx.leader),
        ReapProbe::AlreadyReaped,
        "custody thread must reap the leader last"
    );
    fixture_cleanup(&fx);
}

#[test]
fn drop_custody_leader_dies_on_term_before_descendant() {
    // Transferred cleanup with leader-first termination: the
    // leader dies on TERM, the TERM-ignoring descendant needs
    // the KILL escalation from the transferred sequence.
    let fx = spawn_group_fixture(false, true);
    let mut owned = OwnedProcess::new(fx.leader);
    let (spawner, done) = channel_spawner();
    let outcome = owned.drop_custody(&spawner);
    assert_eq!(outcome, CustodyOutcome::Transferred);
    done.recv_timeout(Duration::from_secs(10))
        .expect("custody thread must finish");
    assert!(fixture_wait_dead(fx.descendant, Duration::from_secs(2)));
    assert_eq!(fixture_reap_probe(fx.leader), ReapProbe::AlreadyReaped);
    fixture_cleanup(&fx);
}

#[test]
fn drop_custody_completes_when_group_dies_on_term() {
    let fx = spawn_group_fixture(false, false);
    let mut owned = OwnedProcess::new(fx.leader);
    let (spawner, _done) = channel_spawner();
    let outcome = owned.drop_custody(&spawner);
    assert_eq!(outcome, CustodyOutcome::Settled);
    assert!(owned.reaped, "bounded attempt must reap the leader last");
    assert!(fixture_wait_dead(fx.descendant, Duration::from_secs(2)));
    assert_eq!(fixture_reap_probe(fx.leader), ReapProbe::AlreadyReaped);
    fixture_cleanup(&fx);
}

#[test]
fn drop_custody_ownership_loss_never_signals() {
    // Foreign reaper: the test kills and reaps the leader
    // itself before custody runs. Ownership can no longer be
    // established, so no signal may be attempted against the
    // (possibly recycled) identity: the descendant must still
    // be alive afterwards.
    let fx = spawn_group_fixture(false, false);
    unsafe { libc::kill(fx.leader, libc::SIGKILL) };
    // Reap the leader exactly once, here in the wait loop: a
    // WNOHANG probe before this loop is destructive (it reaps
    // the leader when the leader has already exited) and races
    // the leader's exit after SIGKILL.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let mut status = 0 as libc::c_int;
        let r = unsafe { libc::waitpid(fx.leader, &mut status, libc::WNOHANG) };
        if r == fx.leader {
            assert!(
                libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGKILL,
                "leader must have terminated by SIGKILL, status={status}"
            );
            break;
        }
        assert!(Instant::now() < deadline, "test must reap the leader itself");
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut owned = OwnedProcess::new(fx.leader);
    let (spawner, _done) = channel_spawner();
    let outcome = owned.drop_custody(&spawner);
    assert_eq!(outcome, CustodyOutcome::Settled);
    assert!(owned.ownership_lost, "ownership loss must be recorded");
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        fixture_pid_alive(fx.descendant),
        "no signal may be attempted after ownership loss"
    );
    fixture_cleanup(&fx);
}

#[test]
fn drop_custody_transfer_failure_is_unresolved() {
    // Fault injection: the spawner always fails. The bounded
    // attempt cannot finish (TERM-ignoring descendant), the
    // transfer fails, and the path must end Unresolved: one
    // final ownership-checked KILL, leader left unreaped —
    // never a claim of reclamation.
    let fx = spawn_group_fixture(false, true);
    let mut owned = OwnedProcess::new(fx.leader);
    let failing_spawner = |_owned: OwnedProcess| -> io::Result<std::thread::JoinHandle<()>> {
        Err(io::Error::new(io::ErrorKind::Other, "injected spawn failure"))
    };
    let outcome = owned.drop_custody(&failing_spawner);
    assert_eq!(outcome, CustodyOutcome::Unresolved);
    assert!(!owned.reaped && !owned.transferred);
    assert!(
        fixture_wait_dead(fx.descendant, Duration::from_secs(2)),
        "final KILL must terminate the descendant"
    );
    assert_eq!(
        fixture_reap_probe(fx.leader),
        ReapProbe::WeReapedIt,
        "leader must be left unreaped (dead but still our zombie), not silently discarded"
    );
    fixture_cleanup(&fx);
}

#[cfg(target_os = "linux")]
#[test]
fn group_enumeration_fails_closed_on_unreadable_or_malformed_entries() {
    let dir = crate::temp::TestDir::new("se2a3-proc-enum");
    let root = dir.path();
    // A numeric entry whose stat file disappeared (ENOENT) is the
    // only skippable case: it may simply have exited mid-scan.
    std::fs::create_dir(root.join("4242")).unwrap();
    assert_eq!(group_live_members_in(root, 4242, None).unwrap(), 0);
    // A malformed stat record fails closed rather than being
    // silently counted as zero live members.
    std::fs::create_dir(root.join("4244")).unwrap();
    std::fs::write(root.join("4244/stat"), "malformed").unwrap();
    assert!(group_live_members_in(root, 4242, None).is_err());
    // A non-ENOENT read error (here a directory where stat is
    // expected) also fails closed.
    let dir2 = crate::temp::TestDir::new("se2a3-proc-enum-io");
    std::fs::create_dir(dir2.path().join("555")).unwrap();
    std::fs::create_dir(dir2.path().join("555/stat")).unwrap();
    assert!(group_live_members_in(dir2.path(), 555, None).is_err());
    // A valid live member of the requested group is counted; the
    // excluded leader is skipped.
    let dir3 = crate::temp::TestDir::new("se2a3-proc-enum-live");
    std::fs::create_dir(dir3.path().join("777")).unwrap();
    std::fs::write(
        dir3.path().join("777/stat"),
        "777 (comm) S 1 777 777 0 0 0",
    )
    .unwrap();
    assert_eq!(group_live_members_in(dir3.path(), 777, None).unwrap(), 1);
    assert_eq!(
        group_live_members_in(dir3.path(), 777, Some(777)).unwrap(),
        0
    );
}

#[cfg(target_os = "linux")]
#[test]
fn group_enumeration_parses_stat_bytes_with_arbitrary_comm_bytes() {
    // N3: /proc/<pid>/stat is parsed as bytes; a non-UTF-8
    // process name (including embedded whitespace/parentheses)
    // neither poisons enumeration nor changes field positions
    // after the last `)`.
    let dir = crate::temp::TestDir::new("se2a3-proc-enum-bytes");
    let root = dir.path();
    std::fs::create_dir(root.join("888")).unwrap();
    std::fs::write(
        root.join("888/stat"),
        b"888 (\xff\xfe\xfd) S 1 888 888 0 0 0".as_slice(),
    )
    .unwrap();
    assert_eq!(group_live_members_in(root, 888, None).unwrap(), 1);
    assert_eq!(
        group_live_members_in(root, 888, Some(888)).unwrap(),
        0
    );
    // A comm containing an inner `)` is legal; fields are taken
    // after the last `)`.
    std::fs::create_dir(root.join("889")).unwrap();
    std::fs::write(
        root.join("889/stat"),
        b"889 (a)\xff) S 1 889 889 0 0 0".as_slice(),
    )
    .unwrap();
    assert_eq!(group_live_members_in(root, 889, None).unwrap(), 1);
    // A zombie member is not counted even with non-UTF-8 comm.
    std::fs::create_dir(root.join("890")).unwrap();
    std::fs::write(
        root.join("890/stat"),
        b"890 (\xff) Z 1 890 890 0 0 0".as_slice(),
    )
    .unwrap();
    assert_eq!(group_live_members_in(root, 890, None).unwrap(), 0);
    // Required numeric fields are still validated (fail-closed).
    std::fs::create_dir(root.join("891")).unwrap();
    std::fs::write(
        root.join("891/stat"),
        b"891 (\xff) S not-a-pid 891 891".as_slice(),
    )
    .unwrap();
    assert!(group_live_members_in(root, 891, None).is_err());
}

#[test]
fn post_fork_reservation_drop_preserves_entry_and_is_abandonable() {
    let registry = CustodyRegistry::new();
    let reservation = registry
        .reserve(DispatchId::mint(), ExecutionId(55), ExecControl::new())
        .expect("reserve");
    let id = reservation.id();
    reservation.mark_post_fork();
    drop(reservation);
    let report = registry.status(id).expect("post-fork entry preserved");
    assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
    assert!(!report.phase.releases_barrier());
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Outstanding(_)
    ));
    let abandoned = registry.abandon(id).expect("abandonment report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Drained
    ));
}

// ---- SE2-H3b-M: macOS closure-bound combination ----
// The pure combination is platform-neutral, so these run on every
// platform even though only macOS consumes the result.

#[test]
fn close_bound_requires_enumeration() {
    assert_eq!(combine_close_bound(None, Some(10240), Some(10240)), None);
    assert_eq!(combine_close_bound(None, None, None), None);
}

#[test]
fn close_bound_refuses_enumeration_without_an_allocation_bound() {
    // SE2-H-E1 finding 3 counterexample: with no allocation
    // component readable, fd 301 — the first number a concurrent
    // dense allocation can take — sat outside the exclusive
    // sweep at bound 301. Enumeration alone is refused now.
    assert_eq!(combine_close_bound(Some(300), None, None), None);
    assert_eq!(combine_close_bound(Some(2), None, None), None);
    // A negative component is not a cap and does not count.
    assert_eq!(combine_close_bound(Some(300), Some(-5), None), None);
    assert_eq!(combine_close_bound(Some(300), None, Some(0)), None);
}

#[test]
fn close_bound_takes_the_maximum_component() {
    assert_eq!(
        combine_close_bound(Some(300), Some(10240), Some(64)),
        Some(10240)
    );
    assert_eq!(combine_close_bound(Some(300), None, Some(65535)), Some(65535));
    // A lowered hard limit must not drag the bound below the
    // enumerated inventory (H3a-M: the descriptor survives);
    // the finite hard limit still serves as the allocation
    // component for intervening allocations.
    assert_eq!(combine_close_bound(Some(300), None, Some(64)), Some(301));
    // An existing descriptor above both caps (opened before a
    // lowering) is covered by the enumeration component.
    assert_eq!(
        combine_close_bound(Some(20000), Some(10240), Some(64)),
        Some(20001)
    );
}

#[test]
fn close_bound_rejects_overflow_and_absurd_components() {
    assert_eq!(combine_close_bound(Some(i32::MAX), Some(10240), None), None);
    assert_eq!(
        combine_close_bound(Some(300), Some(i64::MAX), None),
        None
    );
}

use super::*;
const LIMIT: Duration = Duration::from_secs(5);

fn gate(state: &State, stage: &'static str) -> (mpsc::Receiver<()>, mpsc::Sender<bool>) {
    let (entered, wait) = mpsc::channel();
    let (release, recv) = mpsc::channel();
    *lock(&state.hooks.gate) = Some((stage, entered, recv));
    (wait, release)
}
fn fixture() -> (Arc<State>, mpsc::Receiver<()>) {
    let state = State::new(
        ExecutionId(7),
        DispatchId::mint(),
        Some(Arc::new(mock::MockExecutor::new())),
    );
    let (tx, rx) = mpsc::channel();
    *lock(&state.hooks.exit) = Some(tx);
    (state, rx)
}
fn handle(state: &State) -> ExecHandle {
    let id = state.id;
    ExecHandle::new(
        std::thread::spawn(move || ExecResult::new(id, ExecOutcome::Exited(9))),
        ExecControl::new(),
        id,
        false,
        OutputLimits::default(),
        None,
        12,
    )
    .with_dispatch_id(state.dispatch)
    .with_executor(state.executor.clone().unwrap())
}
#[test]
fn disarmed_waiter_disconnects_and_releases_every_reference() {
    let (state, exit) = fixture();
    let weak = Arc::downgrade(&state);
    let exec = Arc::downgrade(state.executor.as_ref().unwrap());
    let id = state.dispatch;
    let (entered, release) = gate(&state, "entry");
    let ticket = WaiterTicket::launch(state).unwrap();
    entered.recv_timeout(LIMIT).unwrap();
    drop(ticket);
    release.send(true).unwrap();
    exit.recv_timeout(LIMIT).unwrap();
    assert!(weak.upgrade().is_none() && exec.upgrade().is_none());
    assert_eq!(custody_failure(id), None);
}
#[test]
fn last_observer_races_offer_claim_join_and_publication() {
    for stage in ["offer", "claim", "joined", "publication"] {
        for observer_first in [true, false] {
            let (state, exit) = fixture();
            let weak = Arc::downgrade(&state);
            let exec = Arc::downgrade(state.executor.as_ref().unwrap());
            let dispatch = state.dispatch;
            let (entered, release) = gate(&state, stage);
            let ticket = WaiterTicket::launch(state.clone()).unwrap();
            let mut watch = Some(ticket.offer(handle(&state), None));
            entered.recv_timeout(LIMIT).unwrap();
            assert!(watch.as_ref().unwrap().outstanding());
            assert!(watch.as_ref().unwrap().summary().is_none());
            assert_eq!(
                matches!(lock(&state.slot).phase, Phase::Offered(_)),
                stage == "offer"
            );
            if observer_first {
                drop(watch.take());
                assert_eq!(custody_failure(dispatch).unwrap().stage, "in flight");
                let roots = executor_failures(state.executor.as_ref().unwrap());
                assert_eq!(roots.len(), 1);
                assert!(roots[0].in_flight);
                assert_eq!(roots[0].failure.dispatch_id, dispatch);
            }
            release.send(true).unwrap();
            exit.recv_timeout(LIMIT).unwrap();
            if let Some(watch) = watch {
                assert!(!watch.outstanding());
                assert_eq!(watch.summary().unwrap().exit_code, Some(9));
            }
            assert_eq!(state.hooks.joins.load(Ordering::SeqCst), 1);
            assert_eq!(state.hooks.publications.load(Ordering::SeqCst), 1);
            drop(state);
            assert_eq!(custody_failure(dispatch), None);
            assert!(weak.upgrade().is_none() && exec.upgrade().is_none());
        }
    }
}
#[test]
fn offer_guard_finishes_publication_if_retiring_thread_unwinds() {
    for stage in ["before publish", "after publish"] {
        let (state, exit) = fixture();
        let dispatch = state.dispatch;
        let (entered, release) = gate(&state, stage);
        let ticket = WaiterTicket::launch(state.clone()).unwrap();
        let handle = handle(&state);
        let retiring = std::thread::spawn(move || drop(ticket.offer(handle, None)));
        entered.recv_timeout(LIMIT).unwrap();
        release.send(false).unwrap();
        assert!(retiring.join().is_err());
        exit.recv_timeout(LIMIT).unwrap();
        assert_eq!(state.hooks.joins.load(Ordering::SeqCst), 1);
        assert_eq!(state.hooks.publications.load(Ordering::SeqCst), 1);
        assert!(custody_failure(dispatch).is_none());
    }
}

#[derive(Default)]
struct Registry {
    row: Mutex<Option<CustodyReport>>,
    panic_on_lookup: AtomicBool,
    calls: std::sync::atomic::AtomicUsize,
    acks: std::sync::atomic::AtomicUsize,
}
impl ShellExecutor for Registry {
    fn execute(
        &self,
        _: PreparedExecRequest,
        _: ExecControl,
        _: Arc<dyn ExecutionSink>,
    ) -> ExecResult {
        unreachable!()
    }
    fn custody_status(&self, _: CustodyId) -> Option<CustodyReport> {
        assert!(
            !self.panic_on_lookup.load(Ordering::SeqCst),
            "injected registry observer panic"
        );
        self.calls.fetch_add(1, Ordering::SeqCst);
        lock(&self.row).clone()
    }
    fn custody_status_for_dispatch(&self, _: DispatchId) -> Option<CustodyReport> {
        self.custody_status(CustodyId(5))
    }
    fn outstanding_custody(&self) -> Vec<CustodyReport> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        vec![]
    }
    fn acknowledge_custody(&self, _: CustodyId) {
        self.acks.fetch_add(1, Ordering::SeqCst);
    }
    fn abandon_custody(&self, _: CustodyId) -> Option<CustodyReport> {
        let mut wrong = lock(&self.row).clone()?;
        wrong.dispatch_id = DispatchId::mint();
        wrong.phase = CustodyPhase::Abandoned;
        Some(wrong)
    }
    fn shutdown(&self, _: Duration) -> ShutdownOutcome {
        ShutdownOutcome::Outstanding(vec![])
    }
}
#[test]
fn empty_outstanding_does_not_become_drained() {
    let mut session = crate::session::Session::new();
    session
        .attach_executor(Arc::new(Registry::default()))
        .unwrap();
    assert_eq!(
        session.shutdown_executor(Duration::ZERO),
        Some(ShutdownOutcome::Outstanding(vec![]))
    );
}
#[test]
fn one_recovery_pass_on_orphan_and_late_token_on_surviving_watch() {
    for orphan in [true, false] {
        let registry = Arc::new(Registry::default());
        let (id, dispatch) = (ExecutionId(5), DispatchId::mint());
        let state = State::new(id, dispatch, Some(registry.clone()));
        let (done, exit) = mpsc::channel();
        *lock(&state.hooks.exit) = Some(done);
        let (entered, release) = gate(&state, "joined");
        let mut row = unconfirmed_custody_report(
            id,
            dispatch,
            Instant::now(),
            CustodyPhase::Unresolved,
            String::new(),
        );
        row.custody_id = CustodyId(5);
        let worker = std::thread::spawn(move || {
            parked_result(
                id,
                ExecOutcome::Exited(7),
                CleanupStatus::Failed(CleanupFailure::unattempted("injected")),
            )
        });
        let handle = ExecHandle::new(
            worker,
            ExecControl::new(),
            id,
            false,
            OutputLimits::default(),
            None,
            0,
        )
        .with_executor(registry.clone())
        .with_dispatch_id(dispatch);
        let mut watch = Some(
            WaiterTicket::launch(state.clone())
                .unwrap()
                .offer(handle, None),
        );
        entered.recv_timeout(LIMIT).unwrap();
        if orphan {
            drop(watch.take());
            *lock(&registry.row) = Some(row.clone());
        }
        release.send(true).unwrap();
        exit.recv_timeout(LIMIT).unwrap();
        assert_eq!(state.hooks.publications.load(Ordering::SeqCst), 1);
        assert_eq!(
            registry.calls.load(Ordering::SeqCst),
            if orphan { 1 } else { 2 }
        );
        // The waiter is gone even with a non-releasing row. All further
        // queries below are made explicitly by the surviving observer.
        if let Some(watch) = watch {
            assert_eq!(watch.status(), (true, None));
            *lock(&registry.row) = Some(row.clone());
            assert!(watch.outstanding());
            assert_eq!(watch.status(), (true, Some(row.custody_id)));
            assert!(
                watch.abandon_custody().is_none(),
                "mismatched abandonment is not evidence"
            );
            assert!(watch.outstanding());
            assert_eq!(registry.acks.load(Ordering::SeqCst), 0);
            row.phase = CustodyPhase::Reclaimed;
            row.dispatch_id = DispatchId::mint();
            *lock(&registry.row) = Some(row.clone());
            assert!(
                watch.outstanding(),
                "wrong dispatch cannot release known token"
            );
            *lock(&registry.row) = None;
            assert!(watch.outstanding(), "missing known row is not reclaimed");
            row.dispatch_id = dispatch;
            *lock(&registry.row) = Some(row);
            assert!(!watch.outstanding());
            *lock(&registry.row) = None;
            assert!(!watch.outstanding());
            assert_eq!(registry.acks.load(Ordering::SeqCst), 1);
        }
        assert!(custody_failure(dispatch).is_none());
        let weak = Arc::downgrade(&state);
        drop(state);
        assert!(weak.upgrade().is_none());
        if orphan {
            assert_eq!(registry.calls.load(Ordering::SeqCst), 1);
        }
    }
}
#[test]
fn worker_return_on_disconnect_and_delivered_result_on_post_send_panic() {
    let id = ExecutionId(11);
    for delivered in [true, false] {
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = ExecResult::new(id, ExecOutcome::Exited(8));
            if delivered {
                tx.send(result).unwrap();
                panic!("private post-send payload");
            }
            drop(tx);
            result
        });
        let result = join_result(worker, id, Some(rx));
        assert_eq!(result.outcome.exit_code(), Some(8));
        assert_eq!(result.cleanup == CleanupStatus::Complete, !delivered);
    }
}
#[test]
fn handoff_fault_retains_exactly_one_root_in_subprocess() {
    const ENV: &str = "GEV_B2_WAITER_FAULT";
    if let Ok(stage) = std::env::var(ENV) {
        if stage == "compat launch" {
            let (state, _exit) = fixture();
            let dispatch = state.dispatch;
            drop(offer_or_retain(
                state.clone(),
                handle(&state),
                Err(std::io::Error::other("injected launch failure")),
            ));
            drop(state);
            let entries = lock(index());
            assert_eq!(entries.len(), 1);
            assert!(
                matches!(&entries[&dispatch].1, Root::Failed { _worker: Some(work), .. } if work.handle.dispatch_id == dispatch)
            );
            return;
        }
        if stage == "poll" {
            struct Doc;
            impl crate::retrieval::HostDocument for Doc {
                fn source_lines(&self) -> &[String] {
                    &[]
                }
                fn section_entries(&self) -> Vec<crate::retrieval::SectionEntry> {
                    vec![]
                }
                fn find_match_lines(&self, _: &str) -> Vec<usize> {
                    vec![]
                }
            }
            let registry = Arc::new(Registry::default());
            registry.panic_on_lookup.store(true, Ordering::SeqCst);
            let dispatch = DispatchId::mint();
            let state = State::new(ExecutionId(7), dispatch, Some(registry.clone()));
            let (ack, exit) = mpsc::channel();
            *lock(&state.hooks.exit) = Some(ack);
            let ticket = WaiterTicket::launch(state.clone()).unwrap();
            let worker = handle(&state);
            let end = Instant::now() + LIMIT;
            while !worker.worker.is_finished() {
                assert!(Instant::now() < end);
                std::thread::yield_now();
            }
            let mut s = crate::session::Session::with_test_worker(worker, ticket);
            assert!(
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.poll(&Doc))).is_err()
            );
            exit.recv_timeout(LIMIT).unwrap();
            assert_eq!(s.execution_hold().unwrap().dispatch_id, dispatch);
            assert_eq!(s.retirement_summary().unwrap().exit_code, Some(9));
            drop(s);
            drop(state);
            drop(registry);
            let entries = lock(index());
            assert_eq!(entries.len(), 1);
            assert!(
                matches!(&entries[&dispatch].1, Root::Failed { _worker: None, _summary: Some(s), .. } if s.exit_code == Some(9))
            );
            return;
        }
        let stage = ["entry", "offer", "claim", "joined", "publication"]
            .into_iter()
            .find(|&s| stage == s)
            .unwrap();
        let (state, exit) = fixture();
        let weak = Arc::downgrade(&state);
        let executor = Arc::downgrade(state.executor.as_ref().unwrap());
        let dispatch = state.dispatch;
        let (entered, release) = gate(&state, stage);
        let ticket = WaiterTicket::launch(state.clone()).unwrap();
        let session = crate::session::Session::with_test_worker(handle(&state), ticket);
        if stage == "entry" {
            entered.recv_timeout(LIMIT).unwrap();
            release.send(false).unwrap();
            exit.recv_timeout(LIMIT).unwrap();
            drop(session); // failed waiter before direct Session destruction
        } else {
            drop(session); // last observer gone while the waiter is paused
            entered.recv_timeout(LIMIT).unwrap();
            release.send(false).unwrap();
            exit.recv_timeout(LIMIT).unwrap();
        }
        let consumed = matches!(stage, "joined" | "publication");
        assert_eq!(
            state.hooks.joins.load(Ordering::SeqCst),
            usize::from(consumed)
        );
        assert_eq!(state.hooks.publications.load(Ordering::SeqCst), 0);
        drop(state);
        assert!(weak.upgrade().is_none());
        assert!(executor_failed(&executor.upgrade().unwrap()));
        assert_eq!(
            crate::session::Session::new().attach_executor(executor.upgrade().unwrap()),
            Err(crate::session::LoggerAttachRefusal::CustodyOutstanding)
        );
        let info = custody_failure(dispatch).unwrap();
        assert_eq!(custody_failures(), vec![info]);
        let roots = executor_failures(&executor.upgrade().unwrap());
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].failure, info);
        assert!(!roots[0].in_flight);
        assert_eq!(
            roots[0].terminal.as_ref().and_then(|s| s.exit_code),
            consumed.then_some(9)
        );
        assert!(
            executor_failures(&(Arc::new(Registry::default()) as Arc<dyn ShellExecutor>))
                .is_empty()
        );
        let db = lock(index());
        let Root::Failed {
            _worker, _summary, ..
        } = &db[&dispatch].1
        else {
            panic!("unowned failure")
        };
        assert_eq!(
            _worker.as_ref().map(|w| w.handle.dispatch_id),
            (!consumed).then_some(dispatch)
        );
        assert_eq!(
            _summary.as_ref().and_then(|s| s.exit_code),
            consumed.then_some(9)
        );
        return;
    }
    for stage in [
        "compat launch",
        "entry",
        "offer",
        "claim",
        "joined",
        "publication",
        "poll",
    ] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "exec::worker_custody::tests::handoff_fault_retains_exactly_one_root_in_subprocess",
            ])
            .env(ENV, stage)
            .spawn()
            .unwrap();
        let end = Instant::now() + LIMIT * 2;
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "{stage}: {status}");
                break;
            }
            if Instant::now() >= end {
                let _ = child.kill();
                let _ = child.wait();
                panic!("fault child timed out at {stage}");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

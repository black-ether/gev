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
fn handoff_fault_retains_exactly_one_root_in_subprocess() {
    const ENV: &str = "GEV_B2_WAITER_FAULT";
    if let Ok(stage) = std::env::var(ENV) {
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
        let handle = handle(&state);
        if stage == "entry" {
            entered.recv_timeout(LIMIT).unwrap();
            release.send(false).unwrap();
            exit.recv_timeout(LIMIT).unwrap();
            drop(ticket.offer(handle, None));
        } else {
            let watch = ticket.offer(handle, None);
            entered.recv_timeout(LIMIT).unwrap();
            drop(watch);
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
        let info = custody_failure(dispatch).unwrap();
        assert_eq!(custody_failures(), vec![info]);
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
    for stage in ["entry", "offer", "claim", "joined", "publication"] {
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

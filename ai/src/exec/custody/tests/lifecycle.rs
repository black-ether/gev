use super::*;

#[test]
fn duplicate_dispatch_is_refused_and_no_resource_rollback_releases() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let first = reserve(&registry, 7);
    let err = registry
        .reserve(DispatchId(7), ExecutionId(8), ExecControl::new())
        .err()
        .expect("duplicate dispatch must be refused");
    assert!(err.contains("dispatch identity"), "{err}");
    drop(first);
    let second = reserve(&registry, 7);
    let id = second.id();
    second.cancel_no_spawn();
    assert!(registry.status(id).is_none(), "no-resource rollback removes entry");

    // A post-fork unsettled reservation is never rolled back as if no
    // resource existed: it records a queryable failure.
    let post = reserve(&registry, 9);
    let post_id = post.id();
    post.mark_post_fork();
    drop(post);
    let report = registry.status(post_id).expect("post-fork entry retained");
    assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
    assert!(
        report
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("interrupted by unwind")),
        "{report:?}"
    );
    match registry.shutdown(Duration::MAX) {
        ShutdownOutcome::Outstanding(reports) => {
            assert_eq!(reports.len(), 1);
            assert_eq!(reports[0].phase, CustodyPhase::Failed);
        }
        other => panic!("Failed must remain Outstanding: {other:?}"),
    }
    let abandoned = registry.abandon(post_id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(10)),
        ShutdownOutcome::Drained
    ));
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn unrepresentable_shutdown_deadline_cannot_wait_forever_on_active_custody() {
    let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 1);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    let shutdown = registry.clone();
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        tx.send(shutdown.shutdown(Duration::MAX)).unwrap();
    });
    let snapshot = rx.recv_timeout(Duration::from_secs(2));
    // Release even on timeout so the regression cannot strand a worker.
    reservation.cancel_no_spawn();
    worker.join().unwrap();
    assert!(matches!(snapshot, Ok(ShutdownOutcome::Outstanding(r))
        if r.len() == 1 && r[0].custody_id == id && r[0].phase == CustodyPhase::Running));
    assert_eq!(registry.shutdown(Duration::MAX), ShutdownOutcome::Drained);
}

#[test]
fn admission_closure_and_reservation_are_atomic_under_shutdown_race() {
    use std::sync::Barrier;

    for iteration in 0..32u64 {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend, 2);
        let barrier = Arc::new(Barrier::new(2));
        let racer = registry.clone();
        let race_barrier = barrier.clone();
        let dispatch = iteration + 1;
        let reserve_thread = std::thread::spawn(move || {
            race_barrier.wait();
            racer.reserve(
                DispatchId(dispatch),
                ExecutionId(dispatch),
                ExecControl::new(),
            )
        });
        barrier.wait();
        let outcome = registry.shutdown(Duration::ZERO);
        let reserved = reserve_thread.join().expect("reserve thread");
        match reserved {
            Ok(reservation) => {
                assert!(
                    matches!(outcome, ShutdownOutcome::Outstanding(_)),
                    "iteration {iteration}: reserve succeeded so shutdown must observe it: {outcome:?}"
                );
                drop(reservation);
                assert!(
                    matches!(
                        registry.shutdown(Duration::from_millis(10)),
                        ShutdownOutcome::Drained
                    ),
                    "iteration {iteration}: pre-resource rollback should leave nothing outstanding"
                );
            }
            Err(reason) => {
                assert!(reason.contains("shut down"), "{reason}");
                assert!(
                    matches!(outcome, ShutdownOutcome::Drained),
                    "iteration {iteration}: refused reserve cannot be visible to shutdown: {outcome:?}"
                );
            }
        }
        assert_eq!(registry.inner.backend.undisarmed_drops(), 0);
    }
}

#[test]
fn lease_transfer_failure_quarantines_and_abandonment_disposes_once() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    // Force the transfer send to fail with a disconnected receiver,
    // using the actual lease.
    break_reclaimer_transfer(&registry);
    assert_eq!(reservation.settle(lease, None, None), Some(id));

    let failed = registry.status(id).expect("failed entry retained");
    assert_eq!(failed.phase, CustodyPhase::Failed, "{failed:?}");
    assert_eq!(failed.attempts, 1, "{failed:?}");
    assert!(!failed.resources_not_reclaimed, "{failed:?}");
    assert!(backend.attempt_ids().is_empty(), "transfer failure runs no cleanup attempt");
    assert!(backend.disposed_abandoned().is_empty());
    assert_eq!(registry.inner.quarantine.lock().unwrap().len(), 1);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(10)),
        ShutdownOutcome::Outstanding(_)
    ));

    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    assert_eq!(abandoned.attempts, 1, "abandonment is not another attempt");
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert!(backend.attempt_ids().is_empty());
    assert!(registry.inner.quarantine.lock().unwrap().is_empty());

    let repeated = registry.abandon(id).expect("repeated abandon report");
    assert_same_evidence(&repeated, &abandoned);
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(10)),
        ShutdownOutcome::Drained
    ));
    assert_eq!(backend.undisarmed_drops(), 0);
    assert_eq!(backend.attempt_budgets().len(), 0);
}

#[test]
fn terminal_publication_retention_and_acknowledgment_eviction() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let first = settle_inline_reclaimed(&registry, &backend, 1);
    let second = settle_inline_reclaimed(&registry, &backend, 2);
    let first_report = registry.status(first).expect("first retained");
    assert_eq!(first_report.phase, CustodyPhase::Reclaimed);
    assert_eq!(first_report.attempts, 1);
    assert!(!first_report.resources_not_reclaimed);
    assert!(first_report.leader_exit_known);
    assert_eq!(first_report.live_members, Some(0));

    // Producer completion is not holder acknowledgment: at twice the
    // configured capacity admission refuses rather than evicting.
    let refused = registry
        .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
        .err()
        .expect("unacknowledged reports must hit admission backpressure");
    assert!(refused.contains("capacity exhausted"), "{refused}");
    assert!(registry.status(first).is_some());
    assert!(registry.status(second).is_some());

    // Only acknowledged released reports become evictable.
    registry.acknowledge(first);
    assert_eq!(registry.status(first).unwrap().phase, CustodyPhase::Reclaimed);
    let third = settle_inline_reclaimed(&registry, &backend, 4);
    assert!(registry.status(first).is_none(), "acked oldest report evicted");
    assert!(registry.status(second).is_some(), "unacked report retained");
    assert!(registry.status(third).is_some(), "new report retained");
    assert!(matches!(
        registry.shutdown(Duration::MAX),
        ShutdownOutcome::Drained
    ));
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn early_ack_on_non_releasing_phase_is_ignored_until_late_ack() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    let reservation = reserve(&registry, 1);
    let failed_id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    break_reclaimer_transfer(&registry);
    assert_eq!(reservation.settle(lease, None, None), Some(failed_id));
    assert_eq!(
        registry.status(failed_id).expect("failed report").phase,
        CustodyPhase::Failed
    );
    // Early acknowledgment while Failed is ignored.
    registry.acknowledge(failed_id);
    let abandoned = registry.abandon(failed_id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert_eq!(abandoned.attempts, 1);
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);

    // The abandoned report is still unacknowledged; fill to the bound.
    let second = settle_inline_reclaimed(&registry, &backend, 2);
    let refused = registry
        .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
        .err()
        .expect("early ack must not enable eviction");
    assert!(refused.contains("capacity exhausted"), "{refused}");
    assert!(registry.status(failed_id).is_some());
    assert!(registry.status(second).is_some());

    // Acknowledging the released terminal phase permits eviction.
    registry.acknowledge(failed_id);
    let third = settle_inline_reclaimed(&registry, &backend, 3);
    assert!(registry.status(failed_id).is_none());
    assert!(registry.status(second).is_some());
    assert!(registry.status(third).is_some());
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert!(matches!(
        registry.shutdown(Duration::MAX),
        ShutdownOutcome::Drained
    ));
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn observation_paths_do_not_run_cleanup_and_residual_ownership_is_retained() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 4);

    // Settlement observation of an already-reclaimed lease: explicit
    // release only, no attempt, historical error preserved.
    let lease = backend.new_reclaimed_lease(Some("transient enumeration error".to_string()));
    let lease_id = lease.id();
    let reservation = reserve(&registry, 1);
    let reclaimed_id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(reservation.settle(lease, None, None), None);
    let reclaimed = registry.status(reclaimed_id).expect("reclaimed report");
    assert_eq!(reclaimed.phase, CustodyPhase::Reclaimed);
    assert_eq!(reclaimed.attempts, 1);
    assert!(reclaimed.leader_exit_known);
    assert_eq!(reclaimed.live_members, Some(0));
    assert_eq!(
        reclaimed.last_error.as_deref(),
        Some("transient enumeration error")
    );
    assert!(!reclaimed.resources_not_reclaimed);
    assert!(backend.attempt_ids().is_empty());
    assert_eq!(backend.released_reclaimed(), vec![lease_id]);
    assert!(backend.released_lost().is_empty());
    assert!(backend.disposed_abandoned().is_empty());

    // Lost ownership without retainable residual is published
    // terminally and released through the lost-ownership path.
    let lease = backend.new_lease_with(false, true, false, true, None);
    let lost_lease_id = lease.id();
    let reservation = reserve(&registry, 2);
    let lost_id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(reservation.settle(lease, Some("lost".to_string()), None), Some(lost_id));
    let lost = registry.status(lost_id).expect("lost report");
    assert_eq!(lost.phase, CustodyPhase::OwnershipLost);
    assert!(lost.leader_exit_known);
    assert_eq!(lost.last_error.as_deref(), Some("lost"));
    assert_eq!(lost.attempts, 1);
    assert!(backend.attempt_ids().is_empty());
    assert_eq!(backend.released_lost(), vec![lost_lease_id]);
    assert!(registry.inner.quarantine.lock().unwrap().is_empty());

    // Lost ownership with independent residual ownership retains the
    // actual lease in quarantine until recorded abandonment.
    let lease = backend.new_lease_with(false, true, true, true, None);
    let residual_lease_id = lease.id();
    let reservation = reserve(&registry, 3);
    let residual_lost_id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(
        reservation.settle(lease, None, None),
        Some(residual_lost_id)
    );
    let residual_lost = registry.status(residual_lost_id).expect("report");
    assert_eq!(residual_lost.phase, CustodyPhase::OwnershipLost);
    assert!(residual_lost.leader_exit_known);
    assert_eq!(backend.attempt_ids(), Vec::<u64>::new());
    assert!(!backend.released_lost().contains(&residual_lease_id));
    assert!(backend.disposed_abandoned().is_empty());
    assert_eq!(registry.inner.quarantine.lock().unwrap().len(), 1);
    let abandoned = registry
        .abandon(residual_lost_id)
        .expect("residual abandonment report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert_eq!(abandoned.attempts, 1);
    assert_eq!(backend.disposed_abandoned(), vec![residual_lease_id]);
    assert!(backend.attempt_ids().is_empty());

    let abandoned_lost = registry.abandon(lost_id).expect("abandon lost report");
    assert_eq!(abandoned_lost.phase, CustodyPhase::Abandoned);
    assert_eq!(abandoned_lost.attempts, 1);
    assert_eq!(backend.disposed_abandoned(), vec![residual_lease_id]);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(10)),
        ShutdownOutcome::Drained
    ));
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn unwind_observation_uses_established_facts_and_quarantines_residual_lease() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);

    // Unwind after reclamation was already established publishes it
    // without running cleanup or another attempt.
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    let deposit = reservation.deposit_handle();
    let lease = backend.new_reclaimed_lease(Some("historical".to_string()));
    let lease_id = lease.id();
    deposit.on_owned_drop(lease);
    let report = registry.status(id).expect("unwound reclaimed report");
    assert_eq!(report.phase, CustodyPhase::Reclaimed);
    assert_eq!(report.attempts, 1);
    assert!(report.leader_exit_known);
    assert_eq!(report.live_members, Some(0));
    assert_eq!(report.last_error.as_deref(), Some("historical"));
    assert!(backend.attempt_ids().is_empty());
    assert_eq!(backend.released_reclaimed(), vec![lease_id]);
    drop(reservation);

    // Unwind with residual ownership quarantines the actual lease
    // without cleanup and without publishing Reclaimed.
    let reservation = reserve(&registry, 2);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(true);
    let deposit = reservation.deposit_handle();
    let lease = backend.new_lease_with(false, false, true, true, None);
    let lease_id = lease.id();
    deposit.on_owned_drop(lease);
    let report = registry.status(id).expect("unwound quarantined report");
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert_eq!(report.attempts, 1);
    assert!(report.leader_exit_known);
    assert_ne!(report.phase, CustodyPhase::Reclaimed);
    assert!(
        report
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("quarantined")),
        "{report:?}"
    );
    drop(reservation);
    assert!(backend.attempt_ids().is_empty());
    assert!(backend.disposed_abandoned().is_empty());
    assert_eq!(registry.inner.quarantine.lock().unwrap().len(), 1);
    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn reclaimer_rotates_fairly_and_exits_after_settlement() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 4);
    let lease_a = backend.new_residual_lease();
    let lease_a_id = lease_a.id();
    let gate = backend.gate_attempt(lease_a_id);
    let reservation_a = reserve(&registry, 1);
    let id_a = reservation_a.id();
    reservation_a.mark_post_fork();
    reservation_a.begin_cleanup_attempt(false);
    assert_eq!(reservation_a.settle(lease_a, None, None), Some(id_a));
    assert!(
        gate.wait_entered(Duration::from_secs(2)),
        "first attempt was not reached"
    );

    // Enqueue a second unresolved entry while the first attempt is held.
    let lease_b = backend.new_residual_lease();
    let lease_b_id = lease_b.id();
    let reservation_b = reserve(&registry, 2);
    let id_b = reservation_b.id();
    reservation_b.mark_post_fork();
    reservation_b.begin_cleanup_attempt(false);
    assert_eq!(reservation_b.settle(lease_b, None, None), Some(id_b));
    gate.release();

    assert!(
        wait_until(Duration::from_secs(3), || backend.attempts_len() >= 6),
        "reclaimer did not rotate both entries: {:?}",
        backend.attempt_ids()
    );
    let initial_order: Vec<u64> = backend.attempt_ids().into_iter().take(6).collect();
    assert_eq!(
        initial_order,
        vec![
            lease_a_id, lease_b_id, lease_a_id, lease_b_id, lease_a_id, lease_b_id
        ],
        "stubborn entry must not starve the other entry and queue rotates"
    );
    assert!(
        backend
            .attempt_budgets()
            .iter()
            .all(|budget| *budget == RECLAIM_ATTEMPT_BUDGET)
    );

    let report_a = wait_phase(&registry, id_a, CustodyPhase::Unresolved, Duration::from_secs(2));
    let report_b = wait_phase(&registry, id_b, CustodyPhase::Unresolved, Duration::from_secs(2));
    assert!(report_a.attempts >= 2, "{report_a:?}");
    assert!(report_b.attempts >= 2, "{report_b:?}");

    // Explicit abandonment records before disposal and ends both.
    let abandoned_a = registry.abandon(id_a).expect("abandon a");
    let abandoned_b = registry.abandon(id_b).expect("abandon b");
    assert_eq!(abandoned_a.phase, CustodyPhase::Abandoned);
    assert_eq!(abandoned_b.phase, CustodyPhase::Abandoned);
    assert!(abandoned_a.resources_not_reclaimed);
    assert!(abandoned_b.resources_not_reclaimed);
    let mut disposed = backend.disposed_abandoned();
    disposed.sort_unstable();
    let mut expected = vec![lease_a_id, lease_b_id];
    expected.sort_unstable();
    assert_eq!(disposed, expected, "each lease disposed exactly once");
    let repeated = registry.abandon(id_a).expect("repeated abandon");
    assert_same_evidence(&repeated, &abandoned_a);
    assert_eq!(backend.disposed_abandoned().len(), 2);

    // Registry lifetime: take the tracked reclaimer handle, drop the
    // last external handle, and observe eventual idle exit.
    let handle = registry
        .inner
        .reclaimer_join
        .lock()
        .unwrap()
        .take()
        .expect("tracked reclaimer handle");
    drop(registry);
    assert!(
        wait_until(Duration::from_secs(2), || handle.is_finished()),
        "reclaimer thread did not exit after settlement/facade loss"
    );
    handle.join().expect("reclaimer joined");
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn reclaimer_thread_is_single_and_handles_scripted_quarantined_disposition() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    backend.script(
        lease_id,
        vec![Scripted::Quarantined {
            residual: true,
            leader_exit_known: true,
            live_members: Some(1),
            last_error: Some("residual reader unresolved".to_string()),
        }],
    );
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(reservation.settle(lease, None, None), Some(id));
    let report = wait_phase(&registry, id, CustodyPhase::Failed, Duration::from_secs(2));
    assert_eq!(report.attempts, 2, "{report:?}");
    assert!(report.leader_exit_known, "{report:?}");
    assert_eq!(report.live_members, Some(1), "{report:?}");
    assert_eq!(report.last_error.as_deref(), Some("residual reader unresolved"));
    assert!(!report.resources_not_reclaimed);
    assert!(backend.released_reclaimed().is_empty());
    assert!(backend.released_lost().is_empty());
    assert!(backend.disposed_abandoned().is_empty());
    assert_eq!(registry.inner.quarantine.lock().unwrap().len(), 1);
    // Only one reclaimer exists regardless of how many reservations ran.
    assert_eq!(
        registry.inner.reclaimer_join.lock().unwrap().as_ref().map(|h| !h.is_finished()),
        Some(true)
    );
    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert_eq!(abandoned.last_error.as_deref(), Some("residual reader unresolved"));
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn reservation_and_reclaimer_share_the_same_charge() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let r = reserve(&registry, 1);
    let id = r.id();
    let refuse = || {
        assert!(registry
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .is_err())
    };
    refuse();
    let lease = backend.new_residual_lease();
    let gate = backend.gate_attempt(lease.id());
    r.mark_post_fork();
    r.begin_cleanup_attempt(false);
    r.settle(lease, None, None);
    assert!(gate.wait_entered(Duration::from_secs(2)));
    let row = &registry.resources()[0];
    assert_eq!(row.owner, ResourceState::Reclaimer);
    assert!(row.charged);
    assert_eq!(row.report.phase, CustodyPhase::Cleaning);
    assert_eq!(row.report.attempts, 2);
    refuse();
    gate.release();
    wait_phase(
        &registry,
        id,
        CustodyPhase::Unresolved,
        Duration::from_secs(2),
    );
    refuse();
    registry.abandon(id).unwrap();
    assert!(wait_until(Duration::from_secs(2), || !registry.resources()
        [0]
    .charged));
    let next = reserve(&registry, 2);
    assert_eq!(registry.resources().iter().filter(|r| r.charged).count(), 1);
    next.cancel_no_spawn();
}

#[test]
fn retained_charge_survives_report_eviction_and_concurrent_admission() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let lease = backend.new_reclaimed_lease(None);
    backend.panic_release_reclaimed(lease.id(), 1);
    let first = reserve(&registry, 1);
    let id = first.id();
    first.settle(lease, None, None);
    registry.acknowledge(id);
    for d in 2..=4 {
        registry.acknowledge(settle_inline_reclaimed(&registry, &backend, d));
    }
    let start = Arc::new(std::sync::Barrier::new(9));
    let callers: Vec<_> = (5..13)
        .map(|d| {
            let registry = registry.clone();
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                registry.reserve(DispatchId(d), ExecutionId(d), ExecControl::new())
            })
        })
        .collect();
    start.wait();
    let results: Vec<_> = callers.into_iter().map(|c| c.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(results
        .iter()
        .filter_map(|r| r.as_ref().err())
        .all(|e| e.contains("capacity")));
    assert!(registry.status(id).is_none());
    assert_eq!(
        registry
            .status_for_dispatch(DispatchId(1))
            .unwrap()
            .custody_id,
        id
    );
    drop(results);
    assert!(registry
        .reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
        .is_err());
    assert_eq!(backend.release_reclaimed_calls(), 4);
    let retained = registry
        .resources()
        .into_iter()
        .find(|r| r.report.custody_id == id)
        .unwrap();
    assert!(retained.charged && retained.report_evicted);
    assert!(matches!(
        retained.owner,
        ResourceState::Retained {
            operation: "release_reclaimed",
            panicked: true,
            ..
        }
    ));
    assert!(matches!(registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Outstanding(r) if r.len() == 1 && r[0].custody_id == id));
}

// ---- SE3-A atomic closure races and every charged ownership state ----

#[test]
fn se3_a_shutdown_races_reserve_and_bind_atomically_on_embedded_core() {
    use super::super::se3_seams as gates;
    let timeout = Duration::from_secs(3);
    // First park the contender at the actual map-lock attempt (after the
    // reserve fast-path check). Then close while holding that same lock.
    for bind in [false, true] {
        let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
        let contender = if bind { registry.clone() } else { registry.bind_embedded().unwrap() };
        let attempt = if bind { gates::arm_attempt(&registry) } else { gates::arm_reserve_before_lock(&registry) };
        let loser = std::thread::spawn(move || if bind { contender.bind_embedded().err() } else {
            contender.reserve(DispatchId(1), ExecutionId(1), ExecControl::new()).err()
        });
        assert!(attempt.wait_entered(timeout));
        let snapshot = gates::arm_snapshot(&registry);
        let shutdown = registry.clone();
        let winner = std::thread::spawn(move || shutdown.shutdown(Duration::ZERO));
        assert!(snapshot.wait_entered(timeout));
        attempt.release();
        snapshot.release();
        assert!(matches!(winner.join().unwrap(), ShutdownOutcome::Drained));
        assert!(loser.join().unwrap().unwrap().contains("shut down"));
    }
    // Reverse each lock order. Keep the reservation alive through the
    // snapshot: shutdown must actually signal its Running control.
    for bind in [false, true] {
        let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
        let first = if bind { registry.clone() } else { registry.bind_embedded().unwrap() };
        let control = ExecControl::new();
        let c = control.clone();
        let inside = if bind { gates::arm_bind(&registry) } else { gates::arm_reserve_before_insert(&registry) };
        let winner = std::thread::spawn(move || if bind { first.bind_embedded().unwrap(); None } else {
            Some(first.reserve(DispatchId(1), ExecutionId(1), c).unwrap())
        });
        assert!(inside.wait_entered(timeout));
        let attempt = gates::arm_attempt(&registry);
        let shutdown = registry.clone();
        let closer = std::thread::spawn(move || shutdown.shutdown(Duration::ZERO));
        assert!(attempt.wait_entered(timeout));
        attempt.release();
        inside.release();
        let reservation = winner.join().unwrap();
        assert_eq!(matches!(closer.join().unwrap(), ShutdownOutcome::Outstanding(_)), !bind);
        assert_eq!(control.is_cancelled(), !bind);
        if let Some(r) = reservation { r.cancel_no_spawn(); }
        assert!(registry.bind_embedded().is_err());
        assert!(registry.reserve(DispatchId(2), ExecutionId(2), ExecControl::new()).is_err());
    }
    let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
    let inside = gates::arm_reserve_before_insert(&registry);
    let ordinary = registry.clone();
    let worker = std::thread::spawn(move || reserve(&ordinary, 1));
    assert!(inside.wait_entered(timeout));
    let attempt = gates::arm_attempt(&registry);
    let binder = registry.clone();
    let binding = std::thread::spawn(move || binder.bind_embedded().unwrap());
    assert!(attempt.wait_entered(timeout));
    attempt.release();
    inside.release();
    let row = worker.join().unwrap();
    let bound = binding.join().unwrap();
    let sibling = bound
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .expect("live running sibling is admitted concurrently after bind");
    assert_eq!(registry.resources().iter().filter(|r| r.charged).count(), 2);
    row.cancel_no_spawn();
    sibling.cancel_no_spawn();
    assert!(registry.resources().is_empty());
}

#[test]
fn se3_a_embedded_admission_refuses_every_charged_state_and_admits_after_release() {
    // 1. Batch siblings hold charges concurrently, including a live
    // deposit authority tied to a running sibling; rollback restores empty
    // admission.
    {
        let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
        let reservation = reserve(&registry, 1);
        let deposit = reservation.deposit_handle();
        assert_eq!(registry.pending_deposit_authorities(), Ok(1));
        let bound = registry.bind_embedded().expect("bind with running sibling");
        let sibling = bound
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .expect("running sibling admitted concurrently");
        assert_eq!(registry.resources().len(), 2);
        assert_eq!(registry.resources().iter().filter(|r| r.charged).count(), 2);
        assert!(registry.status_for_dispatch(DispatchId(2)).is_some());
        sibling.cancel_no_spawn();
        drop(deposit);
        reservation.cancel_no_spawn();
        assert!(registry.resources().is_empty());
        let next = bound
            .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
            .expect("admit after all siblings released");
        next.cancel_no_spawn();
    }

    // 2. Failed phase with owner Disposed (post-fork drop then last deposit
    // dropped) still holds the barrier and blocks admission until explicit
    // recorded abandonment.
    {
        let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let deposit = reservation.deposit_handle();
        reservation.mark_post_fork();
        drop(reservation);
        drop(deposit);
        let row = registry.resources().into_iter().next().expect("failed row");
        assert!(row.charged, "{row:?}");
        assert_eq!(row.owner, ResourceState::Disposed);
        assert_eq!(row.report.phase, CustodyPhase::Failed);
        let bound = registry.bind_embedded().expect("bind with failed row");
        let err = bound
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .err()
            .expect("failed barrier blocks admission");
        assert!(err.contains("settled"), "{err}");
        let abandoned = registry.abandon(id).expect("explicit abandonment");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(!registry.resources()[0].charged);
        let next = bound
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .expect("recorded abandonment releases the charge");
        next.cancel_no_spawn();
    }

    // 3. Clean unacknowledged report pressure at 2 * capacity refuses before
    // eviction/insertion, leaving both reports intact.
    {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let first = settle_inline_reclaimed(&registry, &backend, 1);
        let second = settle_inline_reclaimed(&registry, &backend, 2);
        assert_eq!(registry.resources().len(), 2);
        let bound = registry.bind_embedded().expect("bind at report pressure");
        let err = bound
            .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
            .err()
            .expect("unacknowledged report pressure refuses");
        assert!(err.contains("report capacity exhausted"), "{err}");
        assert_eq!(registry.resources().len(), 2);
        assert!(registry.status(first).is_some());
        assert!(registry.status(second).is_some());
        assert!(registry.status_for_dispatch(DispatchId(3)).is_none());
    }

    // 4. Acknowledged/evicted charged retained row blocks admission without
    // further eviction or row loss.
    {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let lease = backend.new_reclaimed_lease(None);
        backend.panic_release_reclaimed(lease.id(), 1);
        let first = reserve(&registry, 1);
        let id1 = first.id();
        first.mark_post_fork();
        first.begin_cleanup_attempt(false);
        assert_eq!(first.settle(lease, None, None), None);
        assert_eq!(registry.status(id1).unwrap().phase, CustodyPhase::Reclaimed);
        registry.acknowledge(id1);
        std::thread::sleep(Duration::from_millis(5));
        for dispatch in 2..=4u64 {
            let id = settle_inline_reclaimed(&registry, &backend, dispatch);
            registry.acknowledge(id);
        }
        assert_eq!(registry.resources().len(), 4);
        let fifth = reserve(&registry, 5);
        let fifth_id = fifth.id();
        let retained = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id1)
            .expect("retained row survives eviction flag");
        assert!(retained.charged && retained.report_evicted, "{retained:?}");
        assert!(matches!(retained.owner, ResourceState::Retained { .. }));
        fifth.cancel_no_spawn();
        assert_eq!(registry.resources().len(), 4);
        let bound = registry.bind_embedded().expect("bind with charged evicted row");
        let before: Vec<_> = registry
            .resources()
            .into_iter()
            .map(|r| {
                (
                    r.report.custody_id,
                    r.owner,
                    r.charged,
                    r.report_evicted,
                )
            })
            .collect();
        let err = bound
            .reserve(DispatchId(6), ExecutionId(6), ExecControl::new())
            .err()
            .expect("evicted charged retained row blocks admission");
        assert!(err.contains("settled"), "{err}");
        let after: Vec<_> = registry
            .resources()
            .into_iter()
            .map(|r| {
                (
                    r.report.custody_id,
                    r.owner,
                    r.charged,
                    r.report_evicted,
                )
            })
            .collect();
        assert_eq!(before, after, "refusal must not evict or mutate rows");
        assert!(registry.status_for_dispatch(DispatchId(6)).is_none());
        assert!(registry.status_for_dispatch(DispatchId(1)).is_some());
        assert_eq!(fifth_id, fifth_id);
    }

    // 5. Depositing row gated during publication blocks admission, then
    // explicit disposal allows reuse.
    {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let deposit = reservation.deposit_handle();
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        let gate = backend.gate_observe(lease_id);
        let worker = std::thread::spawn(move || deposit.on_owned_drop(lease));
        assert!(gate.wait_entered(Duration::from_secs(2)));
        assert_eq!(registry.resources()[0].owner, ResourceState::Depositing);
        let bound = registry.bind_embedded().expect("bind while depositing");
        let err = bound
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .err()
            .expect("depositing row blocks admission");
        assert!(err.contains("settled"), "{err}");
        assert_eq!(registry.resources()[0].owner, ResourceState::Depositing);
        gate.release();
        worker.join().unwrap();
        assert_eq!(registry.resources().len(), 1);
        assert!(registry.resources()[0].charged);
        let abandoned = registry.abandon(id).expect("abandon quarantined lease");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(!registry.resources()[0].charged);
        let next = bound
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .expect("reuse after recorded disposal");
        next.cancel_no_spawn();
    }

    // 6. OwnershipLost residual row (no live lease in the caller) blocks
    // admission until explicit recorded abandonment disposes it.
    {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
        let lease = backend.new_lease_with(false, true, true, true, None);
        let lease_id = lease.id();
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        reservation.mark_post_fork();
        reservation.begin_cleanup_attempt(false);
        assert_eq!(reservation.settle(lease, None, None), Some(id));
        assert_eq!(
            registry.status(id).expect("lost report").phase,
            CustodyPhase::OwnershipLost
        );
        let bound = registry.bind_embedded().expect("bind with lost row");
        let err = bound
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .err()
            .expect("ownership-lost barrier blocks admission");
        assert!(err.contains("settled"), "{err}");
        assert_eq!(registry.resources().len(), 1);
        let abandoned = registry.abandon(id).expect("abandon lost row");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(!registry.resources()[0].charged);
        assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
        let next = bound
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .expect("admission reopens after recorded abandonment");
        next.cancel_no_spawn();
    }

    // 7. Windows unknown-acquisition with disposed setup keeps admission and
    // shutdown unresolved without inventing a lease.
    #[cfg(windows)]
    {
        let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
        let reservation = reserve(&registry, 1);
        let _id = reservation.id();
        reservation.mark_post_fork();
        reservation.note_unknown_acquisition();
        reservation.fail_unwound_without_lease("unknown acquisition fixture");
        let row = registry.resources().into_iter().next().unwrap();
        assert!(row.charged, "{row:?}");
        assert_eq!(row.owner, ResourceState::UnknownAcquisition);
        let bound = registry.bind_embedded().expect("bind with unknown acquisition");
        let err = bound
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .err()
            .expect("unknown acquisition blocks admission");
        assert!(err.contains("settled"), "{err}");
        assert_eq!(registry.resources().len(), 1);
        assert!(matches!(
            bound.shutdown(Duration::ZERO),
            ShutdownOutcome::Outstanding(_)
        ));
    }
}

#[test]
fn embedded_admission_status_allows_live_siblings_and_reports_blocked_cleanup() {
    let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
    let bound = registry.bind_embedded().expect("bind");
    let first = bound
        .reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
        .expect("first sibling");
    let first_id = first.id();
    assert_eq!(bound.admission_status(), crate::exec::AdmissionStatus::Ready);
    let second = bound
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .expect("second sibling");
    assert_eq!(
        bound.admission_status(),
        crate::exec::AdmissionStatus::CapacityFull,
        "capacity is bounded even with live siblings"
    );
    second.cancel_no_spawn();
    assert_eq!(
        bound.admission_status_with_pending(1),
        crate::exec::AdmissionStatus::CapacityFull,
        "a pending sibling consumes a capacity slot before its reservation"
    );
    assert_eq!(bound.admission_status_with_pending(0), crate::exec::AdmissionStatus::Ready);
    let second = bound
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .expect("second sibling");
    second.cancel_no_spawn();
    assert_eq!(bound.admission_status(), crate::exec::AdmissionStatus::Ready);
    first.mark_post_fork();
    drop(first);
    match bound.admission_status() {
        crate::exec::AdmissionStatus::Refused(reason) => {
            assert!(reason.contains("settled"), "{reason}");
            assert!(reason.contains("cleanup"), "{reason}");
        }
        other => panic!("expected cleanup refusal, got {other:?}"),
    }
    let abandoned = bound.abandon(first_id).expect("abandon earlier cleanup");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert_eq!(bound.admission_status(), crate::exec::AdmissionStatus::Ready);
}

use super::*;

#[test]
fn pre_creation_deposit_prevents_empty_reservation_rollback() {
    for explicit in [true, false] {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let lease = backend.new_residual_lease();
        let original = lease.id();
        reservation.deposit_handle().on_owned_drop(lease);
        if explicit {
            reservation.cancel_no_spawn();
        } else {
            drop(reservation);
        }
        assert_eq!(
            registry
                .status_for_dispatch(DispatchId(1))
                .unwrap()
                .custody_id,
            id
        );
        assert_eq!(quarantine_lease_ids(&registry), vec![original]);
        assert!(registry
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .is_err());
        assert_eq!(registry.abandon(id).unwrap().attempts, 0);
        assert_eq!(backend.disposed_abandoned(), vec![original]);
    }
}

#[test]
fn interrupted_pending_delivery_is_quarantined_before_concurrent_abandonment() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let r = reserve(&registry, 1);
    let id = r.id();
    let lease = backend.new_residual_lease();
    let original = lease.id();
    let mut owner = LeaseOwner::new(lease);
    registry.inner.disarm_protected(&mut owner);
    let delivery = Delivery {
        core: registry.inner.clone(),
        id,
        shared: r.shared.clone(),
        owner: Some(owner),
    };
    r.settled.set(true);
    r.shared.lock().owner = ResourceState::Reclaimer;
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _pending = delivery;
        panic!("interrupted worker");
    }));
    assert!(interrupted.is_err());
    assert_eq!(registry.resources()[0].owner, ResourceState::Quarantined);
    assert_eq!(quarantine_lease_ids(&registry), vec![original]);
    assert!(registry
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .is_err());
    let callers: Vec<_> = (0..8)
        .map(|_| {
            let registry = registry.clone();
            std::thread::spawn(move || registry.abandon(id).unwrap())
        })
        .collect();
    for caller in callers {
        let report = caller.join().unwrap();
        assert_eq!(report.attempts, 0);
        assert_eq!(report.phase, CustodyPhase::Abandoned);
    }
    assert_eq!(backend.dispose_calls(), 1);
    assert!(!registry.resources()[0].charged);
    reserve(&registry, 2).cancel_no_spawn();
}

#[test]
fn independent_process_and_reader_settlement_remains_valid() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 4);
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    backend.script(
        lease_id,
        vec![
            Scripted::SettleProcess {
                leader_exit_known: true,
            },
            Scripted::SettleReader {
                historical_error: None,
            },
        ],
    );
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(reservation.settle(lease, None, None), Some(id));
    let report = wait_phase(&registry, id, CustodyPhase::Reclaimed, Duration::from_secs(3));
    assert_eq!(
        report.attempts, 3,
        "inline attempt plus process-only and reader-only reclaimer attempts: {report:?}"
    );
    assert!(report.leader_exit_known, "{report:?}");
    assert_eq!(report.live_members, Some(0), "{report:?}");
    assert!(!report.resources_not_reclaimed, "{report:?}");
    assert_eq!(backend.process_cleanups(), vec![lease_id]);
    assert_eq!(backend.reader_cleanups(), vec![lease_id]);
    assert_eq!(backend.attempt_ids(), vec![lease_id, lease_id]);
    assert_eq!(backend.released_reclaimed(), vec![lease_id]);
    assert_eq!(backend.drops(), 1);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(quarantine_lease_ids(&registry).is_empty());

    // Independently lost process identity with a pending reader is
    // retained without retrying/retargeting that identity, and a
    // retry never repeats the settled process cleanup.
    let lost = backend.new_lease_with(false, true, true, true, None);
    let lost_id = lost.id();
    let reservation = reserve(&registry, 2);
    let lost_custody = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(
        reservation.settle(lost, Some("process identity lost".to_string()), None),
        Some(lost_custody)
    );
    let lost_report = registry.status(lost_custody).expect("lost report");
    assert_eq!(lost_report.phase, CustodyPhase::OwnershipLost, "{lost_report:?}");
    assert_eq!(lost_report.attempts, 1, "{lost_report:?}");
    assert!(lost_report.leader_exit_known, "{lost_report:?}");
    assert_eq!(
        lost_report.last_error.as_deref(),
        Some("process identity lost")
    );
    assert!(!lost_report.resources_not_reclaimed, "{lost_report:?}");
    assert_eq!(quarantine_lease_ids(&registry), vec![lost_id]);
    assert_eq!(backend.process_cleanups(), vec![lease_id]);
    assert_eq!(backend.reader_cleanups(), vec![lease_id]);
    assert_eq!(backend.attempts_len(), 2, "no attempt against lost identity");
    assert_eq!(backend.drops(), 1);
    let abandoned = registry.abandon(lost_custody).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    assert_eq!(abandoned.attempts, 1);
    assert_eq!(backend.process_cleanups(), vec![lease_id]);
    assert_eq!(backend.reader_cleanups(), vec![lease_id]);
    assert_eq!(backend.dispose_calls(), 1);
    assert_eq!(backend.disposed_abandoned(), vec![lost_id]);
    assert_eq!(backend.drops(), 2);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Drained
    ));
}

#[test]
fn unused_deposit_handle_does_not_charge_empty_rollback() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    let deposit = reservation.deposit_handle();
    reservation.cancel_no_spawn();
    assert!(
        registry.status(id).is_none(),
        "empty rollback removes entry"
    );
    drop(deposit);
    assert!(registry.resources().is_empty());
    assert!(matches!(
        registry.shutdown(Duration::MAX),
        ShutdownOutcome::Drained
    ));
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn b1_abandon_before_late_deposit_keeps_obligation_charged() {
    for shutdown_observation in [true, false] {
        let backend = FakeBackend::new();
        let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
        let reservation = reserve(&registry, 1);
        let id = reservation.id();
        let deposit = reservation.deposit_handle();
        reservation.mark_post_fork();
        drop(reservation);
        assert_eq!(
            registry.status(id).expect("post-fork entry").phase,
            CustodyPhase::Failed
        );
        let abandoned = registry.abandon(id).expect("abandon report");
        assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
        assert!(abandoned.resources_not_reclaimed);
        let row = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id)
            .expect("abandoned entry");
        assert!(
            row.charged,
            "late-deposit obligation must stay charged after abandonment: {row:?}"
        );
        assert_eq!(row.owner, ResourceState::AwaitingDeposit, "{row:?}");
        let err = registry
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .err()
            .expect("second admission must be refused while obligation remains");
        assert!(err.contains("capacity"), "{err}");
        if shutdown_observation {
            match registry.shutdown(Duration::ZERO) {
                ShutdownOutcome::Outstanding(rows) => {
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0].custody_id, id);
                    assert_eq!(rows[0].phase, CustodyPhase::Abandoned);
                }
                other => panic!("shutdown must not report Drained: {other:?}"),
            }
        }
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        deposit.on_owned_drop(lease);
        assert_eq!(
            backend.disposed_abandoned(),
            vec![lease_id],
            "late deposit must use the recorded abandonment disposal contract"
        );
        let row = registry
            .resources()
            .into_iter()
            .find(|r| r.report.custody_id == id)
            .expect("entry remains as report");
        assert!(!row.charged);
        assert_eq!(row.owner, ResourceState::Disposed);
        assert_eq!(backend.undisarmed_drops(), 0);
        if shutdown_observation {
            assert!(matches!(
                registry.shutdown(Duration::MAX),
                ShutdownOutcome::Drained
            ));
        } else {
            let next = reserve(&registry, 2);
            next.cancel_no_spawn();
        }
    }

    // An unused deposit handle does not permanently charge a genuinely
    // empty post-fork reservation once the last possible deliverer is gone.
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    let deposit = reservation.deposit_handle();
    reservation.mark_post_fork();
    drop(reservation);
    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    let row = registry
        .resources()
        .into_iter()
        .find(|r| r.report.custody_id == id)
        .expect("abandoned entry");
    assert!(row.charged);
    assert_eq!(row.owner, ResourceState::AwaitingDeposit);
    drop(deposit);
    let row = registry
        .resources()
        .into_iter()
        .find(|r| r.report.custody_id == id)
        .expect("report remains");
    assert!(!row.charged);
    assert_eq!(row.owner, ResourceState::Disposed);
    assert!(matches!(
        registry.shutdown(Duration::MAX),
        ShutdownOutcome::Drained
    ));
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn b2_acknowledgement_and_eviction_before_late_deposit_preserve_owner() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    let deposit = reservation.deposit_handle();
    reservation.mark_post_fork();
    drop(reservation);
    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    registry.acknowledge(id);
    for dispatch in 2..=4u64 {
        let report_id = settle_inline_reclaimed(&registry, &backend, dispatch);
        registry.acknowledge(report_id);
    }
    let fifth = reserve(&registry, 5);
    let fifth_id = fifth.id();
    let row = registry
        .resources()
        .into_iter()
        .find(|r| r.report.custody_id == id)
        .expect("eviction must not remove the sole late-deposit destination");
    assert!(row.charged && row.report_evicted, "{row:?}");
    assert_eq!(row.owner, ResourceState::AwaitingDeposit);
    assert_eq!(
        registry
            .status_for_dispatch(DispatchId(1))
            .expect("dispatch association remains recoverable")
            .custody_id,
        id
    );
    assert!(registry.status(id).is_none(), "ordinary report is evicted");
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    deposit.on_owned_drop(lease);
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(quarantine_lease_ids(&registry).is_empty());
    assert_eq!(terminal_retained_len(&registry), 0);
    assert!(registry
        .resources()
        .iter()
        .all(|r| r.report.custody_id != id));
    assert!(registry.status_for_dispatch(DispatchId(1)).is_none());
    fifth.cancel_no_spawn();
    assert_eq!(fifth_id, fifth_id);
    assert!(matches!(
        registry.shutdown(Duration::MAX),
        ShutdownOutcome::Drained
    ));
}

#[test]
fn b3_rollback_racing_in_flight_deposit_cannot_remove_owner() {
    #[derive(Clone, Copy, Debug)]
    enum Rollback {
        Cancel,
        DropPreFork,
        DropPostFork,
    }

    for reclaimed in [true, false] {
        for rollback in [
            Rollback::Cancel,
            Rollback::DropPreFork,
            Rollback::DropPostFork,
        ] {
            let backend = FakeBackend::new();
            let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
            let reservation = reserve(&registry, 1);
            let id = reservation.id();
            let deposit = reservation.deposit_handle();
            let lease = if reclaimed {
                backend.new_reclaimed_lease(None)
            } else {
                backend.new_residual_lease()
            };
            let lease_id = lease.id();
            let gate = backend.gate_observe(lease_id);
            let worker = std::thread::spawn(move || deposit.on_owned_drop(lease));
            assert!(
                gate.wait_entered(Duration::from_secs(2)),
                "deposit did not pause before publication"
            );
            let row = &registry.resources()[0];
            assert!(
                row.charged,
                "in-flight deposit obligation must remain visible: {row:?}"
            );
            assert_eq!(row.owner, ResourceState::Depositing, "{row:?}");
            assert!(
                registry
                    .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
                    .is_err(),
                "in-flight deposit must keep capacity charged"
            );
            assert!(matches!(
                registry.shutdown(Duration::ZERO),
                ShutdownOutcome::Outstanding(rows) if rows.len() == 1
            ));
            match rollback {
                Rollback::Cancel => reservation.cancel_no_spawn(),
                Rollback::DropPreFork => drop(reservation),
                Rollback::DropPostFork => {
                    reservation.mark_post_fork();
                    drop(reservation);
                }
            }
            assert!(
                registry.status(id).is_some(),
                "rollback removed an in-flight deposit entry ({rollback:?}, reclaimed={reclaimed})"
            );
            gate.release();
            worker.join().expect("deposit worker");
            if reclaimed {
                let report = registry.status(id).expect("reclaimed report");
                assert_eq!(report.phase, CustodyPhase::Reclaimed);
                let row = registry
                    .resources()
                    .into_iter()
                    .find(|r| r.report.custody_id == id)
                    .expect("reclaimed row");
                assert!(!row.charged);
                assert_eq!(backend.released_reclaimed(), vec![lease_id]);
                assert_eq!(backend.disposed_abandoned(), Vec::<u64>::new());
                assert!(quarantine_lease_ids(&registry).is_empty());
                assert_eq!(backend.undisarmed_drops(), 0);
                assert!(matches!(
                    registry.shutdown(Duration::MAX),
                    ShutdownOutcome::Drained
                ));
            } else {
                let report = registry.status(id).expect("retained report");
                assert_eq!(report.phase, CustodyPhase::Failed);
                let row = registry
                    .resources()
                    .into_iter()
                    .find(|r| r.report.custody_id == id)
                    .expect("retained row");
                assert!(row.charged);
                assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
                let abandoned = registry.abandon(id).expect("abandon report");
                assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
                assert!(abandoned.resources_not_reclaimed);
                assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
                assert_eq!(backend.undisarmed_drops(), 0);
                assert!(quarantine_lease_ids(&registry).is_empty());
                assert_eq!(terminal_retained_len(&registry), 0);
                assert!(!registry.resources()[0].charged);
                assert!(matches!(
                    registry.shutdown(Duration::MAX),
                    ShutdownOutcome::Drained
                ));
            }
        }
    }
}

#[test]
fn defensive_late_publication_missing_entry_never_panics_or_forgets_owner() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);

    // A terminal hook panic with a missing entry must resurrect a
    // charged, attributable entry with the original diagnostic instead
    // of panicking through a map index or dropping the LeaseOwner.
    let reservation = reserve(&registry, 1);
    let missing = reservation.id();
    let missing_shared = reservation.shared.clone();
    reservation.cancel_no_spawn();
    assert!(registry.status(missing).is_none());
    let lease = backend.new_reclaimed_lease(None);
    let lease_id = lease.id();
    backend.panic_release_reclaimed(lease_id, 1);
    registry.inner.finish_terminal(
        missing,
        &missing_shared,
        LeaseOwner::new(lease),
        TerminalOperation::ReleaseReclaimed,
    );
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
    let rows = registry.resources();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    assert_eq!(row.report.custody_id, missing);
    assert!(row.charged, "{row:?}");
    assert!(
        matches!(
            &row.owner,
            ResourceState::Retained {
                operation: "release_reclaimed",
                reason,
                panicked: true,
            } if reason.contains("release_reclaimed panicked")
        ),
        "{row:?}"
    );
    let diagnostic = row.report.last_error.as_deref().unwrap_or("");
    assert!(diagnostic.contains("entry missing"), "{diagnostic}");
    assert!(
        diagnostic.contains("release_reclaimed panicked"),
        "{diagnostic}"
    );
    let retained = registry.inner.terminal_retained.lock().unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].id, missing);
    assert_eq!(retained[0].operation, "release_reclaimed");
    assert!(retained[0].panic.contains("release_reclaimed panicked"));
    drop(retained);

    // A late deposit whose entry was already removed is resurrected as
    // a separately charged diagnostic entry rather than panicking or
    // forgetting the actual lease.
    let reservation = reserve(&registry, 2);
    let id = reservation.id();
    let deposit = reservation.deposit_handle();
    reservation.cancel_no_spawn();
    assert!(registry.status(id).is_none());
    let late = backend.new_residual_lease();
    let late_id = late.id();
    deposit.on_owned_drop(late);
    assert_eq!(backend.disposed_abandoned(), Vec::<u64>::new());
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
    let rows = registry.resources();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let late_row = rows
        .iter()
        .find(|r| r.report.custody_id == id)
        .expect("late deposit entry");
    assert!(late_row.charged, "{late_row:?}");
    let diagnostic = late_row.report.last_error.as_deref().unwrap_or("");
    assert!(diagnostic.contains("entry missing"), "{diagnostic}");
    assert!(diagnostic.contains("retained"), "{diagnostic}");
    let retained = registry.inner.terminal_retained.lock().unwrap();
    assert_eq!(retained.len(), 2);
    let late_retention = retained
        .iter()
        .find(|r| r.id == id)
        .expect("late retention");
    assert_eq!(late_retention.operation, "late_deposit_unclaimed");
    assert_eq!(late_retention.lease.get().id(), late_id);
    assert!(late_retention.panic.contains("entry missing"));
    drop(retained);
    assert!(matches!(
        registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Outstanding(ref rows)
            if rows.len() == 2
                && rows.iter().any(|r| r.custody_id == missing)
                && rows.iter().any(|r| r.custody_id == id)
    ));
}

#[test]
fn b4_repeated_late_deposits_after_empty_rollback_are_visible_and_fail_closed() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let mut late_owners = Vec::new();
    for dispatch in 1..=5u64 {
        let reservation = match registry.reserve(
            DispatchId(dispatch),
            ExecutionId(dispatch),
            ExecControl::new(),
        ) {
            Ok(reservation) => reservation,
            Err(error) => {
                assert!(error.contains("capacity"), "{error}");
                break;
            }
        };
        let id = reservation.id();
        let deposit = reservation.deposit_handle();
        reservation.cancel_no_spawn();
        let lease = backend.new_residual_lease();
        let lease_id = lease.id();
        deposit.on_owned_drop(lease);
        late_owners.push((id, lease_id));
    }
    assert_eq!(
        late_owners.len(),
        1,
        "capacity-one registry admitted {} repeated late deposits; resources={:?}, terminal_retained={}",
        late_owners.len(),
        registry.resources(),
        terminal_retained_len(&registry)
    );
    let (id, lease_id) = late_owners[0];
    let rows = registry.resources();
    assert_eq!(
        rows.len(),
        1,
        "late owner must have a visible charged entry: {rows:?}"
    );
    let row = &rows[0];
    assert_eq!(row.report.custody_id, id);
    assert_eq!(row.report.dispatch_id, DispatchId(1));
    assert_eq!(row.report.execution_id, ExecutionId(1));
    assert!(row.charged, "{row:?}");
    assert!(
        matches!(row.owner, ResourceState::Retained { .. }),
        "{row:?}"
    );
    let diagnostic = row.report.last_error.as_deref().unwrap_or("");
    assert!(diagnostic.contains("entry missing"), "{diagnostic}");
    assert!(diagnostic.contains("retained"), "{diagnostic}");
    assert!(
        registry.status(id).is_some(),
        "diagnostic report must remain visible"
    );
    assert!(matches!(
        registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Outstanding(ref rows)
            if rows.len() == 1
                && rows[0].custody_id == id
                && rows[0].last_error.as_deref().is_some_and(|e| e.contains("entry missing"))
    ));
    assert_eq!(terminal_retained_len(&registry), 1);
    {
        let retained = registry.inner.terminal_retained.lock().unwrap();
        assert_eq!(retained[0].id, id);
        assert_eq!(retained[0].operation, "late_deposit_unclaimed");
        assert_eq!(retained[0].lease.get().id(), lease_id);
        assert!(retained[0].panic.contains("entry missing"));
    }
    assert!(quarantine_lease_ids(&registry).is_empty());
    assert_eq!(backend.observe_calls(), 0);
    assert_eq!(backend.release_reclaimed_calls(), 0);
    assert_eq!(backend.dispose_calls(), 0);
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn b5_duplicate_residual_deposit_preserves_quarantine() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    let first = reservation.deposit_handle();
    let duplicate = first.clone();
    let lease_a = backend.new_residual_lease();
    let lease_a_id = lease_a.id();
    first.on_owned_drop(lease_a);
    let failed = registry.status(id).expect("quarantined report");
    assert_eq!(failed.phase, CustodyPhase::Failed, "{failed:?}");
    assert_eq!(quarantine_lease_ids(&registry), vec![lease_a_id]);
    let first_row = registry
        .resources()
        .into_iter()
        .find(|r| r.report.custody_id == id)
        .expect("quarantined row");
    assert!(first_row.charged);
    assert_eq!(first_row.owner, ResourceState::Quarantined);

    let lease_b = backend.new_residual_lease();
    let lease_b_id = lease_b.id();
    duplicate.on_owned_drop(lease_b);
    let rows = registry.resources();
    assert_eq!(
        rows.len(),
        2,
        "duplicate ownership must be separately charged and visible: {rows:?}"
    );
    let original = rows
        .iter()
        .find(|r| r.report.custody_id == id)
        .expect("original row");
    assert!(original.charged, "{original:?}");
    assert_eq!(original.owner, ResourceState::Quarantined);
    assert_eq!(quarantine_lease_ids(&registry), vec![lease_a_id]);
    let rejected = rows
        .iter()
        .find(|r| r.report.custody_id != id)
        .expect("rejected duplicate row");
    assert!(rejected.charged, "{rejected:?}");
    assert_eq!(rejected.report.dispatch_id, DispatchId(1));
    assert_eq!(rejected.report.execution_id, ExecutionId(1));
    assert_eq!(rejected.report.phase, CustodyPhase::Failed);
    assert!(
        matches!(
            &rejected.owner,
            ResourceState::Retained { operation: "duplicate_deposit", reason, .. }
                if reason.contains(&format!("{id:?}"))
        ),
        "{rejected:?}"
    );
    let diagnostic = rejected.report.last_error.as_deref().unwrap_or("");
    assert!(diagnostic.contains("unexpected"), "{diagnostic}");
    assert!(diagnostic.contains("retained"), "{diagnostic}");
    assert_eq!(terminal_retained_len(&registry), 1);
    {
        let retained = registry.inner.terminal_retained.lock().unwrap();
        assert_eq!(retained[0].id, rejected.report.custody_id);
        assert_eq!(retained[0].operation, "duplicate_deposit");
        assert_eq!(retained[0].lease.get().id(), lease_b_id);
        assert!(retained[0].panic.contains(&format!("{id:?}")));
    }
    assert_eq!(backend.observe_calls(), 1, "duplicate must not be observed");
    assert_eq!(backend.release_reclaimed_calls(), 0);
    assert_eq!(backend.dispose_calls(), 0);
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(registry
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .is_err());
    assert!(matches!(
        registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Outstanding(ref rows) if rows.len() == 2
    ));

    let abandoned = registry.abandon(id).expect("recorded abandonment");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert_eq!(backend.disposed_abandoned(), vec![lease_a_id]);
    assert_eq!(backend.dispose_calls(), 1);
    assert_eq!(backend.drops(), 1);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert_eq!(quarantine_lease_ids(&registry), Vec::<u64>::new());
    assert_eq!(terminal_retained_len(&registry), 1);
    let rows = registry.resources();
    assert!(
        !rows
            .iter()
            .find(|r| r.report.custody_id == id)
            .expect("abandoned original")
            .charged
    );
    let retained_row = rows
        .iter()
        .find(|r| r.report.custody_id == rejected.report.custody_id)
        .expect("retained duplicate still visible");
    assert!(retained_row.charged, "{retained_row:?}");
    assert!(matches!(
        registry.shutdown(Duration::MAX),
        ShutdownOutcome::Outstanding(ref rows)
            if rows.len() == 1
                && rows[0].custody_id == rejected.report.custody_id
    ));
}

#[test]
fn b5_duplicate_successful_deposit_preserves_retained_owner() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let lease_a = backend.new_reclaimed_lease(None);
    let lease_a_id = lease_a.id();
    backend.panic_release_reclaimed(lease_a_id, usize::MAX);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    let first = reservation.deposit_handle();
    let duplicate = first.clone();
    first.on_owned_drop(lease_a);
    let original = registry
        .resources()
        .into_iter()
        .find(|r| r.report.custody_id == id)
        .expect("retained original owner");
    assert!(original.charged);
    assert!(
        matches!(
            &original.owner,
            ResourceState::Retained {
                operation: "release_reclaimed",
                reason,
                panicked: true,
            } if reason.contains("release_reclaimed panicked")
        ),
        "{original:?}"
    );
    assert_eq!(backend.release_reclaimed_calls(), 1);
    assert_eq!(terminal_retained_len(&registry), 1);
    drop(reservation);

    let lease_b = backend.new_reclaimed_lease(None);
    let lease_b_id = lease_b.id();
    duplicate.on_owned_drop(lease_b);
    let rows = registry.resources();
    assert_eq!(
        rows.len(),
        2,
        "duplicate successful deposit must not release the retained charge: {rows:?}"
    );
    let original = rows
        .iter()
        .find(|r| r.report.custody_id == id)
        .expect("original retained row");
    assert!(original.charged, "{original:?}");
    assert_eq!(original.report.phase, CustodyPhase::Reclaimed);
    assert!(matches!(
        &original.owner,
        ResourceState::Retained {
            operation: "release_reclaimed",
            reason,
            panicked: true,
        } if reason.contains("release_reclaimed panicked")
    ));
    let rejected = rows
        .iter()
        .find(|r| r.report.custody_id != id)
        .expect("rejected duplicate row");
    assert!(rejected.charged, "{rejected:?}");
    assert_eq!(rejected.report.phase, CustodyPhase::Failed);
    assert!(
        matches!(
            &rejected.owner,
            ResourceState::Retained { operation: "duplicate_deposit", reason, .. }
                if reason.contains(&format!("{id:?}"))
        ),
        "{rejected:?}"
    );
    assert_eq!(
        backend.release_reclaimed_calls(),
        1,
        "duplicate must not run a terminal release hook"
    );
    assert_eq!(backend.observe_calls(), 1);
    assert!(backend.released_reclaimed().is_empty());
    assert_eq!(backend.dispose_calls(), 0);
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert_eq!(terminal_retained_len(&registry), 2);
    {
        let retained = registry.inner.terminal_retained.lock().unwrap();
        let original_retention = retained
            .iter()
            .find(|r| r.id == id)
            .expect("original retention preserved");
        assert_eq!(original_retention.lease.get().id(), lease_a_id);
        assert!(original_retention
            .panic
            .contains("release_reclaimed panicked"));
        let rejected_retention = retained
            .iter()
            .find(|r| r.id == rejected.report.custody_id)
            .expect("rejected retention visible");
        assert_eq!(rejected_retention.operation, "duplicate_deposit");
        assert_eq!(rejected_retention.lease.get().id(), lease_b_id);
    }
    assert!(registry
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .is_err());
    assert!(matches!(
        registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Outstanding(ref rows)
            if rows.len() == 2
                && rows.iter().any(|r| r.custody_id == id)
                && rows.iter().any(|r| r.custody_id == rejected.report.custody_id)
    ));
}

#[test]
fn b5_concurrent_duplicate_deposit_preserves_in_flight_owner() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    let first = reservation.deposit_handle();
    let duplicate = first.clone();
    let lease_a = backend.new_residual_lease();
    let lease_a_id = lease_a.id();
    let gate = backend.gate_observe(lease_a_id);
    let worker = std::thread::spawn(move || first.on_owned_drop(lease_a));
    assert!(gate.wait_entered(Duration::from_secs(2)));
    let in_flight = registry
        .resources()
        .into_iter()
        .find(|r| r.report.custody_id == id)
        .expect("in-flight row");
    assert!(in_flight.charged);
    assert_eq!(in_flight.owner, ResourceState::Depositing);

    let lease_b = backend.new_reclaimed_lease(None);
    let lease_b_id = lease_b.id();
    duplicate.on_owned_drop(lease_b);
    let rows = registry.resources();
    assert_eq!(
        rows.len(),
        2,
        "duplicate claim must not reset or hide the in-flight owner: {rows:?}"
    );
    let original = rows
        .iter()
        .find(|r| r.report.custody_id == id)
        .expect("in-flight original");
    assert!(original.charged, "{original:?}");
    assert_eq!(original.owner, ResourceState::Depositing);
    let rejected = rows
        .iter()
        .find(|r| r.report.custody_id != id)
        .expect("rejected duplicate row");
    assert!(rejected.charged, "{rejected:?}");
    assert_eq!(rejected.report.phase, CustodyPhase::Failed);
    assert!(
        matches!(
            &rejected.owner,
            ResourceState::Retained { operation: "duplicate_deposit", reason, .. }
                if reason.contains(&format!("{id:?}"))
        ),
        "{rejected:?}"
    );
    assert_eq!(backend.observe_calls(), 1);
    assert_eq!(backend.release_reclaimed_calls(), 0);
    assert!(backend.released_reclaimed().is_empty());
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(quarantine_lease_ids(&registry).is_empty());
    assert_eq!(terminal_retained_len(&registry), 1);
    {
        let retained = registry.inner.terminal_retained.lock().unwrap();
        assert_eq!(retained[0].id, rejected.report.custody_id);
        assert_eq!(retained[0].operation, "duplicate_deposit");
        assert_eq!(retained[0].lease.get().id(), lease_b_id);
    }
    assert!(registry
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .is_err());
    assert!(matches!(
        registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Outstanding(ref rows) if rows.len() == 2
    ));

    gate.release();
    worker.join().expect("in-flight deposit worker");
    let rows = registry.resources();
    let original = rows
        .iter()
        .find(|r| r.report.custody_id == id)
        .expect("original after publication");
    assert!(original.charged, "{original:?}");
    assert_eq!(original.owner, ResourceState::Quarantined);
    assert_eq!(quarantine_lease_ids(&registry), vec![lease_a_id]);
    let rejected = rows
        .iter()
        .find(|r| r.report.custody_id != id)
        .expect("rejected duplicate after publication");
    assert!(rejected.charged, "{rejected:?}");
    assert_eq!(terminal_retained_len(&registry), 1);
    assert_eq!(
        backend.observe_calls(),
        1,
        "only the authorized lease is observed"
    );
    assert_eq!(backend.release_reclaimed_calls(), 0);
    assert_eq!(backend.drops(), 0);

    let abandoned = registry.abandon(id).expect("abandon original");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert_eq!(backend.disposed_abandoned(), vec![lease_a_id]);
    assert_eq!(backend.dispose_calls(), 1);
    assert_eq!(backend.drops(), 1);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert_eq!(quarantine_lease_ids(&registry), Vec::<u64>::new());
    assert_eq!(terminal_retained_len(&registry), 1);
    assert!(matches!(
        registry.shutdown(Duration::MAX),
        ShutdownOutcome::Outstanding(ref rows)
            if rows.len() == 1
                && rows[0].custody_id == rejected.report.custody_id
    ));
}

#[test]
fn b5_repeated_missing_entry_deposit_gets_separate_charged_retention() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    let first = reservation.deposit_handle();
    let duplicate = first.clone();
    reservation.cancel_no_spawn();
    let lease_a = backend.new_residual_lease();
    let lease_a_id = lease_a.id();
    first.on_owned_drop(lease_a);
    let restored = registry
        .resources()
        .into_iter()
        .find(|r| r.report.custody_id == id)
        .expect("missing entry resurrected");
    assert!(restored.charged, "{restored:?}");
    assert!(
        matches!(
            &restored.owner,
            ResourceState::Retained {
                operation: "late_deposit_unclaimed",
                ..
            }
        ),
        "{restored:?}"
    );

    let lease_b = backend.new_residual_lease();
    let lease_b_id = lease_b.id();
    duplicate.on_owned_drop(lease_b);
    let rows = registry.resources();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let restored = rows
        .iter()
        .find(|r| r.report.custody_id == id)
        .expect("restored original");
    assert!(restored.charged, "{restored:?}");
    assert!(
        matches!(
            &restored.owner,
            ResourceState::Retained {
                operation: "late_deposit_unclaimed",
                ..
            }
        ),
        "{restored:?}"
    );
    let rejected = rows
        .iter()
        .find(|r| r.report.custody_id != id)
        .expect("rejected repeated deposit");
    assert!(rejected.charged, "{rejected:?}");
    assert!(
        matches!(
            &rejected.owner,
            ResourceState::Retained { operation: "duplicate_deposit", reason, .. }
                if reason.contains(&format!("{id:?}"))
        ),
        "{rejected:?}"
    );
    assert_eq!(backend.observe_calls(), 0);
    assert_eq!(backend.release_reclaimed_calls(), 0);
    assert_eq!(backend.dispose_calls(), 0);
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(quarantine_lease_ids(&registry).is_empty());
    assert_eq!(terminal_retained_len(&registry), 2);
    {
        let retained = registry.inner.terminal_retained.lock().unwrap();
        let first_retention = retained
            .iter()
            .find(|r| r.id == id)
            .expect("restored retention");
        assert_eq!(first_retention.operation, "late_deposit_unclaimed");
        assert_eq!(first_retention.lease.get().id(), lease_a_id);
        let duplicate_retention = retained
            .iter()
            .find(|r| r.id == rejected.report.custody_id)
            .expect("duplicate retention");
        assert_eq!(duplicate_retention.operation, "duplicate_deposit");
        assert_eq!(duplicate_retention.lease.get().id(), lease_b_id);
    }
    assert!(registry
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .is_err());
    assert!(matches!(
        registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Outstanding(ref rows) if rows.len() == 2
    ));
}

#[test]
fn b5_duplicate_after_completed_transfer_is_charged_and_visible() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    let first = reservation.deposit_handle();
    let duplicate = first.clone();
    let lease_a = backend.new_reclaimed_lease(None);
    let lease_a_id = lease_a.id();
    first.on_owned_drop(lease_a);
    let completed = registry
        .resources()
        .into_iter()
        .find(|r| r.report.custody_id == id)
        .expect("completed original");
    assert!(!completed.charged, "{completed:?}");
    assert_eq!(completed.owner, ResourceState::Disposed);
    assert_eq!(backend.released_reclaimed(), vec![lease_a_id]);
    drop(reservation);

    let lease_b = backend.new_reclaimed_lease(None);
    let lease_b_id = lease_b.id();
    duplicate.on_owned_drop(lease_b);
    let rows = registry.resources();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let original = rows
        .iter()
        .find(|r| r.report.custody_id == id)
        .expect("original completed row");
    assert!(!original.charged, "{original:?}");
    assert_eq!(original.owner, ResourceState::Disposed);
    let rejected = rows
        .iter()
        .find(|r| r.report.custody_id != id)
        .expect("rejected invalid deposit");
    assert!(rejected.charged, "{rejected:?}");
    assert_eq!(rejected.report.phase, CustodyPhase::Failed);
    assert!(
        matches!(
            &rejected.owner,
            ResourceState::Retained { operation: "duplicate_deposit", reason, .. }
                if reason.contains(&format!("{id:?}"))
        ),
        "{rejected:?}"
    );
    assert_eq!(backend.observe_calls(), 1);
    assert_eq!(backend.release_reclaimed_calls(), 1);
    assert_eq!(backend.dispose_calls(), 0);
    assert_eq!(backend.drops(), 1);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert_eq!(terminal_retained_len(&registry), 1);
    {
        let retained = registry.inner.terminal_retained.lock().unwrap();
        assert_eq!(retained[0].id, rejected.report.custody_id);
        assert_eq!(retained[0].operation, "duplicate_deposit");
        assert_eq!(retained[0].lease.get().id(), lease_b_id);
    }
    assert!(registry
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .is_err());
    assert!(matches!(
        registry.shutdown(Duration::ZERO),
        ShutdownOutcome::Outstanding(ref rows)
            if rows.len() == 1
                && rows[0].custody_id == rejected.report.custody_id
    ));
}

// ---- SE3-A embedded binding, admission fence and deposit authority races ----

#[test]
fn se3_a_embedded_binding_is_sticky_and_refuses_old_rebound_and_faulted_handles() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let old = registry.clone();
    let bound = registry.bind_embedded().expect("first bind succeeds");

    // The original handle and older clones remain unbound and are refused
    // on the bound core with no map mutation.
    let err = registry
        .reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
        .err()
        .expect("original handle refused after bind");
    assert!(err.contains("unbound"), "{err}");
    let err = old
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .err()
        .expect("old clone refused after bind");
    assert!(err.contains("unbound"), "{err}");
    assert!(registry.resources().is_empty());
    assert!(registry.status_for_dispatch(DispatchId(1)).is_none());
    assert!(registry.status_for_dispatch(DispatchId(2)).is_none());

    // Clones of the bound handle inherit the marker.
    let bound_clone = bound.clone();
    let reservation = bound_clone
        .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
        .expect("bound clone reserves");
    reservation.cancel_no_spawn();
    assert_eq!(bound.pending_deposit_authorities(), Ok(0));

    // Second bind, bind from an unbound sibling and bind from a bound handle
    // are all refused; the registry stays bound.
    assert!(bound.bind_embedded().is_err());
    assert!(bound_clone.bind_embedded().is_err());
    assert!(old.bind_embedded().is_err());
    assert!(registry.bind_embedded().is_err());

    // Shutdown under the same map lock refuses later binding.
    let closed = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 1);
    assert!(matches!(
        closed.shutdown(Duration::ZERO),
        ShutdownOutcome::Drained
    ));
    let err = closed.bind_embedded().err().expect("bind after close refused");
    assert!(err.contains("shut down"), "{err}");

    // A sticky accounting fault refuses binding and the read-only view.
    let faulted = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 1);
    faulted.inner.set_deposit_accounting_fault();
    let err = faulted.bind_embedded().err().expect("bind with fault refused");
    assert!(err.contains("fault"), "{err}");
    assert!(faulted.pending_deposit_authorities().is_err());
    assert!(faulted.bind_embedded().is_err());
}

#[test]
fn se3_a_bind_and_reserve_races_are_linearized_under_the_map_lock() {
    use crate::exec::custody::se3_seams;

    for iteration in 0..8 {
        // Bind holds the map lock first: old-handle reserve blocks, then is
        // refused as unbound once binding publishes the sticky flag.
        let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
        let old = registry.clone();
        let gate = se3_seams::arm_bind(&registry);
        let binder = registry.clone();
        let bind_thread = std::thread::spawn(move || binder.bind_embedded());
        assert!(
            gate.wait_entered(Duration::from_secs(2)),
            "iteration {iteration}: bind did not reach the map-lock seam"
        );
        let reserver = old.clone();
        let reserve_thread = std::thread::spawn(move || {
            reserver.reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
        });
        std::thread::sleep(Duration::from_millis(10));
        assert!(
            !reserve_thread.is_finished(),
            "iteration {iteration}: old reserve must block on the held map lock"
        );
        gate.release();
        let bound = bind_thread.join().unwrap().expect("bind succeeds");
        let refused = reserve_thread
            .join()
            .unwrap()
            .err()
            .expect("old handle refused after bind");
        assert!(refused.contains("unbound"), "{refused}");
        assert!(registry.resources().is_empty());
        assert!(registry.status_for_dispatch(DispatchId(1)).is_none());
        let next = bound
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .expect("bound handle reserved");
        next.cancel_no_spawn();
    }

    for iteration in 0..8 {
        // Old-handle reserve pauses before acquiring the map lock; binding
        // completes first and the later reserve is refused as unbound.
        let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
        let old = registry.clone();
        let gate = se3_seams::arm_reserve_before_lock(&registry);
        let reserver = old.clone();
        let reserve_thread = std::thread::spawn(move || {
            reserver.reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
        });
        assert!(
            gate.wait_entered(Duration::from_secs(2)),
            "iteration {iteration}: reserve did not reach the pre-lock seam"
        );
        let bound = registry
            .bind_embedded()
            .expect("bind wins while old reserve is paused before map lock");
        gate.release();
        let refused = reserve_thread
            .join()
            .unwrap()
            .err()
            .expect("old handle refused after bind");
        assert!(refused.contains("unbound"), "{refused}");
        assert!(registry.resources().is_empty());
        assert!(registry.status_for_dispatch(DispatchId(1)).is_none());
        let next = bound
            .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
            .expect("bound handle reserved");
        next.cancel_no_spawn();
    }
}

#[test]
fn se3_a_two_bound_reservations_are_serialized_into_exactly_one_admission() {
    use crate::exec::custody::se3_seams;

    let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 4);
    let bound = registry.bind_embedded().expect("bind");
    let gate = se3_seams::arm_reserve_before_insert(&registry);
    let first_registry = bound.clone();
    let first = std::thread::spawn(move || {
        first_registry.reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
    });
    assert!(gate.wait_entered(Duration::from_secs(2)));
    let second_registry = bound.clone();
    let second = std::thread::spawn(move || {
        second_registry.reserve(DispatchId(2), ExecutionId(1), ExecControl::new())
    });
    std::thread::sleep(Duration::from_millis(10));
    assert!(
        !second.is_finished(),
        "second reservation must serialize behind the map lock"
    );
    gate.release();
    let one = first.join().unwrap();
    let two = second.join().unwrap();
    let (winner, winner_dispatch, loser_error, loser_dispatch) = match (one, two) {
        (Ok(winner), Err(loser_error)) => (winner, DispatchId(1), loser_error, DispatchId(2)),
        (Err(loser_error), Ok(winner)) => (winner, DispatchId(2), loser_error, DispatchId(1)),
        (Ok(_), Ok(_)) => panic!("both reservations succeeded"),
        (Err(_), Err(_)) => panic!("both reservations failed"),
    };
    assert!(loser_error.contains("settled"), "{loser_error}");
    assert_eq!(registry.resources().len(), 1);
    assert!(registry.status_for_dispatch(winner_dispatch).is_some());
    assert!(registry.status_for_dispatch(loser_dispatch).is_none());
    winner.cancel_no_spawn();
    assert!(registry.resources().is_empty());
    assert!(registry.status_for_dispatch(winner_dispatch).is_none());
}

#[test]
fn se3_a_deposit_authorities_fence_rollback_clone_late_publication_and_reuse() {
    // Unused capability held across empty rollback blocks admission until
    // its single Drop releases the fence; true Reclaimed release admits
    // the next execution.
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let bound = registry.bind_embedded().expect("bind");
    let reservation = bound
        .reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
        .expect("reserve");
    let id = reservation.id();
    let deposit = reservation.deposit_handle();
    assert_eq!(bound.pending_deposit_authorities(), Ok(1));
    reservation.cancel_no_spawn();
    assert!(bound.status(id).is_none());
    let refused = bound
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .err()
        .expect("live capability fences admission");
    assert!(refused.contains("deposit authorit"), "{refused}");
    drop(deposit);
    assert_eq!(bound.pending_deposit_authorities(), Ok(0));
    assert!(bound.resources().is_empty());
    let next = bound
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .expect("reuse after unused capability drop");
    let next_id = next.id();
    next.mark_post_fork();
    next.begin_cleanup_attempt(false);
    let lease = backend.new_reclaimed_lease(None);
    assert_eq!(next.settle(lease, None, None), None);
    assert_eq!(bound.status(next_id).unwrap().phase, CustodyPhase::Reclaimed);
    let after = bound
        .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
        .expect("reuse only after true release");
    after.cancel_no_spawn();
    assert_eq!(bound.pending_deposit_authorities(), Ok(0));

    // Clone plus rollback: the fence stays raised until both capabilities
    // are gone; a late publication restores a charged row before decrement.
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let bound = registry.bind_embedded().expect("bind");
    let reservation = bound
        .reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
        .expect("reserve");
    let id = reservation.id();
    let first = reservation.deposit_handle();
    let second = first.clone();
    assert_eq!(bound.pending_deposit_authorities(), Ok(2));
    reservation.cancel_no_spawn();
    assert!(bound.status(id).is_none());
    assert!(bound
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .is_err());
    drop(first);
    assert_eq!(bound.pending_deposit_authorities(), Ok(1));
    assert!(bound
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .is_err());
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    second.on_owned_drop(lease);
    assert_eq!(bound.pending_deposit_authorities(), Ok(0));
    let rows = bound.resources();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].charged, "{rows:?}");
    assert_eq!(rows[0].report.custody_id, id);
    assert_eq!(rows[0].report.phase, CustodyPhase::Failed);
    assert!(matches!(
        &rows[0].owner,
        ResourceState::Retained {
            operation: "late_deposit_unclaimed",
            ..
        }
    ));
    let refused = bound
        .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
        .err()
        .expect("late published owner keeps admission closed");
    assert!(refused.contains("settled"), "{refused}");
    assert_eq!(bound.resources().len(), 1);
    let retained = bound.inner.terminal_retained.lock().unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].lease.get().id(), lease_id);
}

#[test]
fn se3_a_publication_disarm_gate_keeps_fence_closed_until_retention_publishes() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let bound = registry.bind_embedded().expect("bind");
    let reservation = bound
        .reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
        .expect("reserve");
    let id = reservation.id();
    let deposit = reservation.deposit_handle();
    reservation.cancel_no_spawn();
    assert!(bound.status(id).is_none());
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    let gate = backend.gate_disarm(lease_id);
    let worker = std::thread::spawn(move || deposit.on_owned_drop(lease));
    assert!(gate.wait_entered(Duration::from_secs(2)));
    assert!(bound.resources().is_empty());
    assert_eq!(bound.pending_deposit_authorities(), Ok(1));
    let refused = bound
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .err()
        .expect("in-flight publication keeps admission closed");
    assert!(refused.contains("deposit authorit"), "{refused}");
    assert!(bound.resources().is_empty());
    gate.release();
    worker.join().unwrap();
    assert_eq!(bound.pending_deposit_authorities(), Ok(0));
    let rows = bound.resources();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].charged);
    assert_eq!(rows[0].report.custody_id, id);
    assert!(matches!(
        &rows[0].owner,
        ResourceState::Retained {
            operation: "late_deposit_unclaimed",
            ..
        }
    ));
    let refused = bound
        .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
        .err()
        .expect("retained late owner keeps admission closed");
    assert!(refused.contains("settled"), "{refused}");
    assert_eq!(bound.resources().len(), 1);
}

#[test]
fn se3_a_duplicate_late_deposits_stay_charged_and_block_embedded_admission() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let bound = registry.bind_embedded().expect("bind");
    let reservation = bound
        .reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
        .expect("reserve");
    let id = reservation.id();
    let first = reservation.deposit_handle();
    let second = first.clone();
    reservation.cancel_no_spawn();
    let lease_a = backend.new_residual_lease();
    let lease_b = backend.new_residual_lease();
    first.on_owned_drop(lease_a);
    assert_eq!(bound.pending_deposit_authorities(), Ok(1));
    assert!(bound
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .is_err());
    second.on_owned_drop(lease_b);
    assert_eq!(bound.pending_deposit_authorities(), Ok(0));
    let rows = bound.resources();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows.iter().all(|r| r.charged));
    assert!(rows.iter().all(|r| {
        r.report.dispatch_id == DispatchId(1)
            && r.report.execution_id == ExecutionId(1)
            && r.report.phase == CustodyPhase::Failed
    }));
    let original = rows
        .iter()
        .find(|r| r.report.custody_id == id)
        .expect("resurrected original row");
    assert!(matches!(
        &original.owner,
        ResourceState::Retained {
            operation: "late_deposit_unclaimed",
            ..
        }
    ));
    let duplicate = rows
        .iter()
        .find(|r| r.report.custody_id != id)
        .expect("synthetic duplicate diagnostic row");
    assert!(matches!(
        &duplicate.owner,
        ResourceState::Retained {
            operation: "duplicate_deposit",
            ..
        }
    ));
    let refused = bound
        .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
        .err()
        .expect("duplicate charged rows block admission");
    assert!(refused.contains("settled"), "{refused}");
    assert_eq!(bound.resources().len(), 2);
}

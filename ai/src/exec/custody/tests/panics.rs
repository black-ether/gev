use super::*;

#[test]
fn panic_quarantine_preserves_attempts_error_and_abandon_records_before_dispose() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    backend.script(lease_id, vec![Scripted::Panic]);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(true);
    assert_eq!(reservation.settle(lease, None, None), Some(id));

    let failed = wait_phase(&registry, id, CustodyPhase::Failed, Duration::from_secs(3));
    assert_eq!(failed.attempts, 2, "inline plus panicked reclaimer attempt: {failed:?}");
    assert!(failed.leader_exit_known, "{failed:?}");
    assert!(
        failed
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("panicked")),
        "{failed:?}"
    );
    assert!(!failed.resources_not_reclaimed, "only Abandoned sets this");
    assert!(backend.disposed_abandoned().is_empty());
    assert_eq!(registry.inner.quarantine.lock().unwrap().len(), 1);
    assert_eq!(backend.attempt_ids(), vec![lease_id]);
    assert_eq!(backend.attempt_budgets(), vec![RECLAIM_ATTEMPT_BUDGET]);

    match registry.shutdown(Duration::from_secs(5)) {
        ShutdownOutcome::Outstanding(reports) => {
            assert_eq!(reports.len(), 1);
            assert_eq!(reports[0].phase, CustodyPhase::Failed);
        }
        other => panic!("quarantined failure must remain Outstanding: {other:?}"),
    }

    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert_eq!(abandoned.attempts, failed.attempts, "no hidden new attempt");
    assert_eq!(abandoned.last_error, failed.last_error);
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert_eq!(backend.attempt_ids(), vec![lease_id]);
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn observation_panic_during_settle_quarantines_actual_lease_and_publishes_failed() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    backend.panic_observe(lease_id, usize::MAX);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(true);
    // No panic may escape; the actual lease and established facts are
    // retained and published truthfully.
    assert_eq!(
        reservation.settle(lease, Some("cleanup failed".to_string()), Some(2)),
        Some(id)
    );
    let report = registry.status(id).expect("failed report retained");
    assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
    assert_eq!(report.attempts, 1, "{report:?}");
    assert!(report.leader_exit_known, "{report:?}");
    assert_eq!(report.live_members, Some(2), "{report:?}");
    assert!(!report.resources_not_reclaimed, "{report:?}");
    let error = report.last_error.as_deref().unwrap_or("");
    assert!(error.contains("cleanup failed"), "{error}");
    assert!(error.contains("observation panicked"), "{error}");
    assert!(
        error.contains(&format!("test backend observe panicked for lease {lease_id}")),
        "original panic text preserved: {error}"
    );
    assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
    assert_eq!(backend.observe_calls(), 1);
    assert_eq!(backend.attempts_len(), 0, "no hidden cleanup attempt");
    assert_eq!(backend.drops(), 0, "actual lease not dropped");
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Outstanding(ref reports)
            if reports.len() == 1 && reports[0].phase == CustodyPhase::Failed
    ));

    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    assert_eq!(abandoned.attempts, 1, "no hidden abandonment attempt");
    assert_eq!(backend.observe_calls(), 1, "failing observe hook not repeated");
    assert_eq!(backend.dispose_calls(), 1);
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert_eq!(backend.drops(), 1, "actual lease disposed exactly once");
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(quarantine_lease_ids(&registry).is_empty());
    assert_eq!(terminal_retained_len(&registry), 0);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Drained
    ));
}

#[test]
fn observation_panic_preserves_unknown_facts() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    backend.panic_observe(lease_id, usize::MAX);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(reservation.settle(lease, None, None), Some(id));
    let report = registry.status(id).expect("failed report retained");
    assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
    assert_eq!(report.attempts, 1, "{report:?}");
    assert!(!report.leader_exit_known, "unknown exit fact stays unknown");
    assert_eq!(report.live_members, None, "unknown member count stays unknown");
    assert!(!report.resources_not_reclaimed, "only Abandoned sets it: {report:?}");
    assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn observation_panic_during_unwind_quarantines_and_preserves_unknowns() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    let deposit = reservation.deposit_handle();
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    backend.panic_observe(lease_id, usize::MAX);
    deposit.on_owned_drop(lease);
    let report = registry.status(id).expect("unwind failed report retained");
    assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
    assert_eq!(report.attempts, 1, "{report:?}");
    assert!(!report.leader_exit_known, "{report:?}");
    assert_eq!(report.live_members, None, "{report:?}");
    assert!(!report.resources_not_reclaimed, "{report:?}");
    let error = report.last_error.as_deref().unwrap_or("");
    assert!(error.contains("unwind"), "{error}");
    assert!(error.contains("observation panicked"), "{error}");
    assert!(error.contains("quarantined, not reclaimed"), "{error}");
    assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
    assert_eq!(backend.observe_calls(), 1);
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
    drop(reservation);

    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert_eq!(backend.observe_calls(), 1, "failing observe hook not repeated");
    assert_eq!(backend.dispose_calls(), 1);
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert_eq!(backend.drops(), 1);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Drained
    ));
}

#[test]
fn disarming_panic_during_settle_quarantines_and_disposal_does_not_repeat_disarm() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    backend.panic_disarm(lease_id, usize::MAX);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(reservation.settle(lease, None, None), Some(id));
    let report = registry.status(id).expect("failed report retained");
    assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
    assert_eq!(report.attempts, 1, "{report:?}");
    assert!(report.leader_exit_known, "{report:?}");
    assert_eq!(report.live_members, None, "{report:?}");
    assert!(!report.resources_not_reclaimed, "{report:?}");
    let error = report.last_error.as_deref().unwrap_or("");
    assert!(error.contains("transfer"), "{error}");
    assert!(error.contains("disarm"), "{error}");
    assert!(
        error.contains(&format!("test backend disarm_drop panicked for lease {lease_id}")),
        "original panic text preserved: {error}"
    );
    assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
    assert_eq!(backend.observe_calls(), 1);
    assert_eq!(backend.disarm_calls(), 1);
    assert_eq!(backend.attempts_len(), 0);
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Outstanding(_)
    ));

    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    assert_eq!(abandoned.attempts, 1, "{abandoned:?}");
    assert_eq!(
        backend.disarm_calls(),
        1,
        "disposal must not depend on repeating the failed disarm hook"
    );
    assert_eq!(backend.dispose_calls(), 1);
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert_eq!(backend.drops(), 1);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(quarantine_lease_ids(&registry).is_empty());
    let repeated = registry.abandon(id).expect("repeated abandon");
    assert_same_evidence(&repeated, &abandoned);
    assert_eq!(backend.dispose_calls(), 1, "exactly-once disposal");
    assert_eq!(backend.drops(), 1);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Drained
    ));
}

#[test]
fn disarming_panic_during_unwind_quarantines_actual_lease() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(true);
    let deposit = reservation.deposit_handle();
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    backend.panic_disarm(lease_id, usize::MAX);
    deposit.on_owned_drop(lease);
    let report = registry.status(id).expect("unwind failed report retained");
    assert_eq!(report.phase, CustodyPhase::Failed, "{report:?}");
    assert_eq!(report.attempts, 1, "{report:?}");
    assert!(report.leader_exit_known, "{report:?}");
    let error = report.last_error.as_deref().unwrap_or("");
    assert!(error.contains("unwind"), "{error}");
    assert!(error.contains("quarantined, not reclaimed"), "{error}");
    assert!(error.contains("disarm"), "{error}");
    assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
    assert_eq!(backend.disarm_calls(), 1);
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
    drop(reservation);

    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert_eq!(backend.disarm_calls(), 1);
    assert_eq!(backend.dispose_calls(), 1);
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert_eq!(backend.drops(), 1);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Drained
    ));
}

#[test]
fn disarming_panic_during_reclaimer_retry_quarantines_and_stops_retry() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    let gate = backend.gate_attempt(lease_id);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(reservation.settle(lease, None, None), Some(id));
    assert!(
        gate.wait_entered(Duration::from_secs(2)),
        "reclaimer attempt was not reached"
    );
    // The transfer already disarmed once; the next disarm is the
    // reclaimer's between-attempt disarm, which must be protected.
    backend.panic_disarm(lease_id, 1);
    gate.release();
    let report = wait_phase(&registry, id, CustodyPhase::Failed, Duration::from_secs(3));
    assert_eq!(report.attempts, 2, "inline plus one reclaimer attempt: {report:?}");
    let error = report.last_error.as_deref().unwrap_or("");
    assert!(error.contains("disarm"), "{error}");
    assert!(
        error.contains(&format!("test backend disarm_drop panicked for lease {lease_id}")),
        "{error}"
    );
    assert!(error.contains("retry not scheduled"), "{error}");
    assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);
    assert_eq!(backend.disarm_calls(), 2);
    assert_eq!(backend.attempts_len(), 1);
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        backend.attempts_len(),
        1,
        "failed retry disarm must quarantine, not schedule another attempt"
    );
    assert_eq!(
        registry.status(id).expect("entry retained").phase,
        CustodyPhase::Failed
    );

    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert_eq!(abandoned.attempts, 2);
    assert_eq!(backend.disarm_calls(), 2, "disposal does not repeat disarm hook");
    assert_eq!(backend.dispose_calls(), 1);
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert_eq!(backend.drops(), 1);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Drained
    ));
}

#[test]
fn abandon_observation_panic_records_abandoned_without_repeating_observe_or_extra_attempt() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 2);
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    let gate = backend.gate_attempt(lease_id);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(reservation.settle(lease, None, None), Some(id));
    assert!(
        gate.wait_entered(Duration::from_secs(2)),
        "reclaimer attempt was not reached"
    );
    // Next observe is the explicit-abandonment ownership check.
    backend.panic_observe(lease_id, 1);
    let shared = registry.inner.shared_for_entry(id).expect("entry");
    let abandon_registry = registry.clone();
    let abandoner = std::thread::spawn(move || abandon_registry.abandon(id));
    assert!(
        wait_until(Duration::from_secs(2), || shared.lock().abandon_requested),
        "abandon request was not recorded"
    );
    gate.release();
    let abandoned = abandoner
        .join()
        .expect("abandon thread")
        .expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    assert_eq!(abandoned.attempts, 2, "{abandoned:?}");
    let error = abandoned.last_error.as_deref().unwrap_or("");
    assert!(error.contains("observation panicked"), "{error}");
    assert!(
        error.contains(&format!("test backend observe panicked for lease {lease_id}")),
        "{error}"
    );
    assert_eq!(backend.observe_calls(), 2, "settle observe + one aborted observe");
    assert_eq!(backend.dispose_calls(), 1);
    assert_eq!(backend.disposed_abandoned(), vec![lease_id]);
    assert_eq!(backend.drops(), 1);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(quarantine_lease_ids(&registry).is_empty());
    assert_eq!(terminal_retained_len(&registry), 0);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Drained
    ));
}

#[test]
fn terminal_dispose_panic_preserves_abandonment_and_retains_lease_once() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 1);
    let lease = backend.new_residual_lease();
    let lease_id = lease.id();
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    break_reclaimer_transfer(&registry);
    assert_eq!(reservation.settle(lease, None, None), Some(id));
    let failed = registry.status(id).expect("failed report");
    assert_eq!(failed.phase, CustodyPhase::Failed, "{failed:?}");
    assert_eq!(quarantine_lease_ids(&registry), vec![lease_id]);

    backend.panic_dispose(lease_id, usize::MAX);
    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    assert_eq!(abandoned.attempts, 1, "{abandoned:?}");
    assert_eq!(backend.dispose_calls(), 1);
    assert!(backend.disposed_abandoned().is_empty());
    assert_eq!(backend.drops(), 0, "retained lease not destructively dropped");
    assert_eq!(backend.undisarmed_drops(), 0);
    assert!(quarantine_lease_ids(&registry).is_empty());
    assert_eq!(terminal_retained_len(&registry), 1);
    {
        let retained = registry.inner.terminal_retained.lock().unwrap();
        let entry = &retained[0];
        assert_eq!(entry.id, id);
        assert_eq!(entry.lease.get().id(), lease_id);
        assert_eq!(entry.operation, "dispose_abandoned");
        assert!(
            entry.panic.contains(&format!(
                "test backend dispose_abandoned panicked for lease {lease_id}"
            )),
            "{}",
            entry.panic
        );
    }
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Outstanding(ref rows) if rows.len() == 1
    ));
    let repeated = registry.abandon(id).expect("repeated abandon");
    assert_same_evidence(&repeated, &abandoned);
    assert_eq!(backend.dispose_calls(), 1, "no duplicate disposal");
    assert_eq!(backend.drops(), 0);
    assert_eq!(terminal_retained_len(&registry), 1);
    assert_eq!(backend.undisarmed_drops(), 0);
}

#[test]
fn terminal_release_panics_keep_proven_evidence_and_retain_lease() {
    let backend = FakeBackend::new();
    let registry = CustodyRegistry::with_backend_capacity(backend.clone(), 4);

    // Confirmed reclamation: a release panic keeps Reclaimed evidence
    // and the released barrier, retaining the actual lease.
    let lease = backend.new_reclaimed_lease(Some("historical".to_string()));
    let lease_id = lease.id();
    backend.panic_release_reclaimed(lease_id, usize::MAX);
    let reservation = reserve(&registry, 1);
    let reclaimed_id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(reservation.settle(lease, None, None), None);
    let reclaimed = registry.status(reclaimed_id).expect("reclaimed report");
    assert_eq!(reclaimed.phase, CustodyPhase::Reclaimed, "{reclaimed:?}");
    assert_eq!(reclaimed.attempts, 1, "{reclaimed:?}");
    assert_eq!(reclaimed.last_error.as_deref(), Some("historical"));
    assert!(!reclaimed.resources_not_reclaimed, "{reclaimed:?}");
    assert_eq!(backend.release_reclaimed_calls(), 1);
    assert!(backend.released_reclaimed().is_empty());
    assert_eq!(backend.drops(), 0);
    assert_eq!(backend.undisarmed_drops(), 0);
    assert_eq!(terminal_retained_len(&registry), 1);
    {
        let retained = registry.inner.terminal_retained.lock().unwrap();
        let entry = &retained[0];
        assert_eq!(entry.id, reclaimed_id);
        assert_eq!(entry.lease.get().id(), lease_id);
        assert_eq!(entry.operation, "release_reclaimed");
        assert!(entry.panic.contains("release_reclaimed panicked"));
    }
    assert!(
        registry.outstanding().is_empty(),
        "Reclaimed barrier must remain released after terminal panic"
    );
    let repeated = registry.abandon(reclaimed_id).expect("terminal abandon report");
    assert_same_evidence(&repeated, &reclaimed);
    assert_eq!(backend.release_reclaimed_calls(), 1, "no duplicate release");

    // Lost ownership without residual ownership: release panic keeps
    // OwnershipLost evidence/barrier, then explicit abandonment
    // releases the barrier without duplicate disposal.
    let lease = backend.new_lease_with(false, true, false, true, None);
    let lease_id = lease.id();
    backend.panic_release_lost(lease_id, usize::MAX);
    let reservation = reserve(&registry, 2);
    let lost_id = reservation.id();
    reservation.mark_post_fork();
    reservation.begin_cleanup_attempt(false);
    assert_eq!(
        reservation.settle(lease, Some("lost".to_string()), None),
        Some(lost_id)
    );
    let lost = registry.status(lost_id).expect("lost report");
    assert_eq!(lost.phase, CustodyPhase::OwnershipLost, "{lost:?}");
    assert_eq!(lost.attempts, 1, "{lost:?}");
    assert_eq!(lost.last_error.as_deref(), Some("lost"));
    assert!(!lost.resources_not_reclaimed, "{lost:?}");
    assert_eq!(backend.release_lost_calls(), 1);
    assert!(backend.released_lost().is_empty());
    assert_eq!(backend.drops(), 0);
    assert_eq!(terminal_retained_len(&registry), 2);
    let retained_lost_id = {
        let retained = registry.inner.terminal_retained.lock().unwrap();
        let entry = &retained[1];
        assert_eq!(entry.id, lost_id);
        assert_eq!(entry.lease.get().id(), lease_id);
        assert_eq!(entry.operation, "release_ownership_lost");
        assert!(entry.panic.contains("release_ownership_lost panicked"));
        entry.lease.get().id()
    };
    assert_eq!(retained_lost_id, lease_id);
    assert!(
        registry
            .outstanding()
            .iter()
            .any(|r| r.custody_id == lost_id
                && r.phase == CustodyPhase::OwnershipLost),
        "OwnershipLost barrier remains held after terminal panic"
    );
    let abandoned = registry.abandon(lost_id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned, "{abandoned:?}");
    assert!(abandoned.resources_not_reclaimed, "{abandoned:?}");
    assert_eq!(backend.dispose_calls(), 0, "retained lease not disposed twice");
    assert_eq!(backend.release_lost_calls(), 1);
    assert_eq!(backend.drops(), 0);
    assert_eq!(terminal_retained_len(&registry), 2);
    assert!(matches!(
        registry.shutdown(Duration::from_millis(20)),
        ShutdownOutcome::Outstanding(ref rows) if rows.len() == 2
    ));
    assert_eq!(backend.undisarmed_drops(), 0);
}

// ---- SE3-A publication unwind, checked accounting and poison recovery ----

#[test]
fn se3_a_publication_unwind_fails_closed_without_decrement_or_fabricated_row() {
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
    assert!(bound.status(id).is_none());
    assert_eq!(bound.pending_deposit_authorities(), Ok(2));

    crate::exec::custody::se3_seams::arm_publication_panic(&bound, id);
    let lease = backend.new_residual_lease();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        first.on_owned_drop(lease)
    }));
    assert!(unwound.is_err(), "injected publication panic must unwind");
    assert!(
        bound.pending_deposit_authorities().is_err(),
        "publication unwind must set the sticky accounting fault"
    );
    assert!(
        bound.resources().is_empty(),
        "an incomplete publication must not fabricate a row"
    );
    assert_eq!(backend.drops(), 0, "the retained lease is not destructively dropped");
    let refused = bound
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .err()
        .expect("fault keeps embedded admission closed");
    assert!(refused.contains("fault"), "{refused}");

    // The sibling clone is still live, but the sticky fault never clears and
    // its ordinary Drop cannot reopen admission or double-decrement.
    drop(second);
    assert!(bound.pending_deposit_authorities().is_err());
    assert!(bound
        .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
        .is_err());
    assert!(bound.resources().is_empty());
}

#[test]
fn se3_a_publication_panic_seam_is_isolated_by_registry_identity_and_custody_id() {
    let backend_a = FakeBackend::new();
    let registry_a = CustodyRegistry::with_backend_capacity(backend_a.clone(), 2);
    let bound_a = registry_a.bind_embedded().expect("bind A");
    let backend_b = FakeBackend::new();
    let registry_b = CustodyRegistry::with_backend_capacity(backend_b.clone(), 2);
    let bound_b = registry_b.bind_embedded().expect("bind B");

    let reservation_a = bound_a
        .reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
        .expect("reserve A");
    let id_a = reservation_a.id();
    assert_eq!(id_a, CustodyId(1));
    let reservation_b = bound_b
        .reserve(DispatchId(1), ExecutionId(1), ExecControl::new())
        .expect("reserve B");
    let id_b = reservation_b.id();
    assert_eq!(id_b, id_a, "both registries issue the same first custody id");

    let deposit_a = reservation_a.deposit_handle();
    reservation_a.cancel_no_spawn();
    let deposit_b = reservation_b.deposit_handle();
    reservation_b.cancel_no_spawn();

    // Arm only registry A's equal-id missing-entry publication path.
    crate::exec::custody::se3_seams::arm_publication_panic(&bound_a, id_a);

    // Registry B has the same CustodyId(1) but must not consume A's seam or
    // fault its own accounting; its late publication retains a normal row.
    let lease_b = backend_b.new_residual_lease();
    let published_b = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        deposit_b.on_owned_drop(lease_b)
    }));
    assert!(published_b.is_ok(), "B must not trip A's panic seam");
    assert_eq!(bound_b.pending_deposit_authorities(), Ok(0));
    let rows_b = bound_b.resources();
    assert_eq!(rows_b.len(), 1, "{rows_b:?}");
    assert!(rows_b[0].charged);
    assert_eq!(rows_b[0].report.custody_id, id_b);
    assert!(matches!(
        &rows_b[0].owner,
        ResourceState::Retained {
            operation: "late_deposit_unclaimed",
            ..
        }
    ));

    // Registry A's own equal-id publication still hits its armed seam.
    let lease_a = backend_a.new_residual_lease();
    let published_a = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        deposit_a.on_owned_drop(lease_a)
    }));
    assert!(published_a.is_err(), "A's armed seam must still fire");
    assert!(bound_a.pending_deposit_authorities().is_err());
    assert!(bound_a.resources().is_empty());
    assert_eq!(bound_b.pending_deposit_authorities(), Ok(0));
    assert_eq!(bound_b.resources().len(), 1);
}

#[test]
fn se3_a_checked_deposit_accounting_overflow_and_underflow_fail_closed() {
    // Overflow at registration returns an uncounted capability whose Drop
    // does not underflow or clear the sticky fault.
    {
        let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
        registry
            .inner
            .deposit_authorities
            .store(usize::MAX, Ordering::SeqCst);
        let reservation = reserve(&registry, 1);
        let deposit = reservation.deposit_handle();
        assert!(registry.pending_deposit_authorities().is_err());
        let err = registry
            .bind_embedded()
            .err()
            .expect("faulted registry cannot bind");
        assert!(err.contains("fault"), "{err}");
        drop(deposit);
        assert_eq!(
            registry
                .inner
                .deposit_authorities
                .load(Ordering::SeqCst),
            usize::MAX,
            "an uncounted capability must not decrement"
        );
        assert!(registry.pending_deposit_authorities().is_err());
        reservation.cancel_no_spawn();
    }

    // Underflow during Drop sets the sticky fault and leaves the count at 0.
    {
        let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
        let reservation = reserve(&registry, 1);
        let deposit = reservation.deposit_handle();
        assert_eq!(registry.pending_deposit_authorities(), Ok(1));
        registry
            .inner
            .deposit_authorities
            .store(0, Ordering::SeqCst);
        drop(deposit);
        assert!(registry.pending_deposit_authorities().is_err());
        assert_eq!(
            registry
                .inner
                .deposit_authorities
                .load(Ordering::SeqCst),
            0
        );
        assert!(registry.bind_embedded().is_err());
        reservation.cancel_no_spawn();
    }
}

#[test]
fn se3_a_poisoned_map_and_entry_locks_recover_without_hidden_admission() {
    let registry = CustodyRegistry::with_backend_capacity(FakeBackend::new(), 2);
    let reservation = reserve(&registry, 1);
    let id = reservation.id();
    reservation.mark_post_fork();
    drop(reservation);
    let bound = registry.bind_embedded().expect("bind");

    let poisoned_map = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = registry.inner.map.lock().expect("fresh map lock");
        panic!("poison map fixture");
    }));
    assert!(poisoned_map.is_err());
    assert!(registry.inner.map.is_poisoned());

    let refused = bound
        .reserve(DispatchId(2), ExecutionId(2), ExecControl::new())
        .err()
        .expect("poison recovery still sees the charged row");
    assert!(refused.contains("settled"), "{refused}");
    assert_eq!(registry.resources().len(), 1);

    let poisoned_entry = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let shared = registry.inner.shared_for_entry(id).expect("entry");
        let _guard = shared.lock();
        panic!("poison entry fixture");
    }));
    assert!(poisoned_entry.is_err());
    assert!(
        registry
            .inner
            .shared_for_entry(id)
            .expect("entry")
            .state
            .is_poisoned()
    );
    let refused = bound
        .reserve(DispatchId(3), ExecutionId(3), ExecControl::new())
        .err()
        .expect("poisoned entry lock still reports charged cleanup");
    assert!(refused.contains("settled"), "{refused}");
    let abandoned = registry.abandon(id).expect("abandon failed cleanup");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(registry.resources().iter().all(|r| !r.charged));
    let next = bound
        .reserve(DispatchId(4), ExecutionId(4), ExecControl::new())
        .expect("poison recovery admits only after release");
    next.cancel_no_spawn();
}

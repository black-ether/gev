use super::*;

#[test]
fn valid_disposable_handle_acquisition_and_release() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let event = create_event_handle();
    let raw = event.raw().expect("valid handle has raw value");
    assert!(handle_is_open(raw));

    event.close().expect("close succeeds");
    assert!(test_seams::handle_was_closed(raw));
    assert_eq!(test_seams::close_attempts(), 1);
}

#[test]
fn invalid_handle_sentinels_are_rejected_per_acquisition_api() {
    let _fixture = fixture_guard();
    assert_eq!(
        match OwnedHandle::from_null_on_failure(ptr::null_mut()) {
            Ok(_) => panic!("NULL must be rejected for a NULL-failure API"),
            Err(error) => error,
        },
        HandleAcquireError::FailureSentinel(HandleFailureSentinel::Null)
    );
    assert_eq!(
        match OwnedHandle::from_invalid_value_on_failure(INVALID_HANDLE_VALUE) {
            Ok(_) => panic!(
                "INVALID_HANDLE_VALUE must be rejected for an INVALID_HANDLE_VALUE-failure API"
            ),
            Err(error) => error,
        },
        HandleAcquireError::FailureSentinel(HandleFailureSentinel::InvalidHandleValue)
    );
    assert_eq!(
        match OwnedHandle::from_null_on_failure(INVALID_HANDLE_VALUE) {
            Ok(_) => panic!("INVALID_HANDLE_VALUE is not a valid owned handle"),
            Err(error) => error,
        },
        HandleAcquireError::UnexpectedInvalidHandleValue
    );
    assert_eq!(
        match OwnedHandle::from_invalid_value_on_failure(ptr::null_mut()) {
            Ok(_) => panic!("NULL is not a valid owned handle"),
            Err(error) => error,
        },
        HandleAcquireError::UnexpectedNull
    );
}

#[test]
fn ownership_transfer_moves_resource_owner_without_copy() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let raw = create_event_raw();
    let disposable = OwnedHandle::from_null_on_failure(raw).expect("valid event handle");
    let settlement = SettlementHandle::from_owned_handle(disposable);
    assert_eq!(settlement.raw(), Some(raw));

    let mut lease = WindowsLease {
        process: Some(settlement),
        ..WindowsLease::empty()
    };
    assert_eq!(lease.process_raw(), Some(raw));
    let backend = WindowsBackend;
    backend.release_reclaimed(&mut lease);
    assert!(test_seams::handle_was_closed(raw));
    assert_eq!(test_seams::close_attempts(), 1);
}

#[test]
fn exactly_once_disposal_closes_only_once() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let event = create_event_handle();
    let raw = event.raw().expect("raw handle");
    let mut owner = event;
    assert_eq!(owner.try_close_in_place(), HandleCloseOutcome::Closed);
    assert_eq!(
        owner.try_close_in_place(),
        HandleCloseOutcome::AlreadyReleased
    );
    assert!(test_seams::handle_was_closed(raw));
    assert_eq!(test_seams::close_attempts(), 1);
}

#[test]
fn reservation_rollback_when_no_resource_acquired() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let execution = ExecutionId(1);
    let pre = registry
        .reserve_pre_creation(dispatch, execution, ExecControl::new())
        .expect("reservation succeeds");
    let id = pre.custody_id();
    let before = registry
        .status_for_dispatch(dispatch)
        .expect("dispatch lookup exists before creation");
    assert_eq!(before.custody_id, id);
    assert_eq!(before.phase, crate::exec::CustodyPhase::Running);

    pre.cancel_no_spawn();
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.outstanding().is_empty());
    assert_eq!(test_seams::close_attempts(), 0);
}

#[test]
fn explicit_acquisition_failure_ignores_undefined_outputs_and_rolls_back() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(2), ExecControl::new())
        .expect("reservation succeeds");
    let id = pre.custody_id();
    let armed = pre.arm_process_output_slot();

    // Failure outputs may be undefined garbage. Write real open handles
    // into the output slot to prove explicit failure ignores them and
    // never infers success from nonzero/non-null output fields.
    let process_raw = create_event_raw();
    let thread_raw = create_event_raw();
    let result = armed.acquire_process(|outputs| {
        write_outputs_ptr(outputs, process_raw, thread_raw);
        false
    });
    assert!(result.is_err());

    assert!(registry.status(id).is_none());
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.outstanding().is_empty());
    assert!(handle_is_open(process_raw));
    assert!(handle_is_open(thread_raw));
    assert_eq!(test_seams::close_attempts(), 0);

    close_manual(process_raw);
    close_manual(thread_raw);
    assert_eq!(test_seams::close_attempts(), 2);
}

#[test]
fn panic_before_arming_rolls_back_without_fabricating_ownership() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(3), ExecControl::new())
        .expect("reservation succeeds");
    let id = pre.custody_id();

    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _pre = pre;
        panic!("ownership test seam: panic before arming");
    }));
    assert!(panic.is_err());

    assert!(registry.status(id).is_none());
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.outstanding().is_empty());
    assert_eq!(test_seams::close_attempts(), 0);
}

#[test]
fn panic_after_arming_before_acquisition_rolls_back_without_fabricating_ownership() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(4), ExecControl::new())
        .expect("reservation succeeds");
    let id = pre.custody_id();
    let armed = pre.arm_process_output_slot();

    test_seams::arm_panic_before_acquisition();
    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _ = armed.acquire_process(|_outputs| {
            panic!("acquisition closure must not run after pre-acquisition panic")
        });
    }));
    assert!(panic.is_err());

    assert!(registry.status(id).is_none());
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert!(registry.outstanding().is_empty());
    assert_eq!(test_seams::close_attempts(), 0);
}

#[test]
fn unknown_acquisition_outcome_retains_entry_without_adopting_outputs() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(5), ExecControl::new())
        .expect("reservation succeeds");
    let id = pre.custody_id();
    let armed = pre.arm_process_output_slot();
    let process_raw = create_event_raw();
    let thread_raw = create_event_raw();

    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _ = armed.acquire_process(|outputs| {
            write_outputs_ptr(outputs, process_raw, thread_raw);
            panic!("simulated acquisition interrupted before outcome was confirmed");
        });
    }));
    assert!(panic.is_err());

    let report = registry
        .status_for_dispatch(dispatch)
        .expect("dispatch lookup must survive unknown acquisition unwind");
    let row = &registry.resources()[0];
    assert!(row.acquisition_unknown && row.charged);
    assert_eq!(
        row.owner,
        crate::exec::custody::ResourceState::UnknownAcquisition
    );
    assert_eq!(report.custody_id, id);
    assert_eq!(report.phase, CustodyPhase::Failed);
    let error = report
        .last_error
        .as_deref()
        .expect("truthful unknown-acquisition error");
    assert!(error.contains("acquisition outcome unknown"));
    assert!(error.contains("not interpreted"));
    assert!(registry.status(id).is_some());
    assert_eq!(registry.outstanding().len(), 1);
    // Output fields were undefined and must never be adopted or closed.
    assert!(handle_is_open(process_raw));
    assert!(handle_is_open(thread_raw));
    assert_eq!(test_seams::close_attempts(), 0);

    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(abandoned
        .last_error
        .as_deref()
        .is_some_and(|error| error.contains("acquisition outcome unknown")));
    assert!(registry.outstanding().is_empty());
    assert!(handle_is_open(process_raw));
    assert!(handle_is_open(thread_raw));
    assert_eq!(test_seams::close_attempts(), 0);

    close_manual(process_raw);
    close_manual(thread_raw);
    assert_eq!(test_seams::close_attempts(), 2);
}

#[test]
fn panic_after_confirmed_acquisition_success_retains_handles_in_quarantine() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(6), ExecControl::new())
        .expect("reservation succeeds");
    let id = pre.custody_id();
    let armed = pre.arm_process_output_slot();
    let process_raw = create_event_raw();
    let thread_raw = create_event_raw();

    test_seams::arm_panic_after_acquisition_success();
    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _ = armed.acquire_process(|outputs| {
            write_outputs_ptr(outputs, process_raw, thread_raw);
            true
        });
    }));
    assert!(panic.is_err());

    let report = registry
        .status_for_dispatch(dispatch)
        .expect("dispatch lookup must survive unwind after confirmed acquisition");
    assert_eq!(report.custody_id, id);
    assert_eq!(report.phase, CustodyPhase::Failed);
    let error = report.last_error.as_deref().expect("truthful unwind error");
    assert!(error.contains("unwind"));
    assert!(error.contains("quarantined"));
    assert!(error.contains("not reclaimed"));
    assert!(registry.status(id).is_some());
    assert_eq!(registry.outstanding().len(), 1);
    // Actual acquired handles remain open and owned by quarantine until
    // explicit recorded abandonment.
    assert!(handle_is_open(process_raw));
    assert!(handle_is_open(thread_raw));
    assert_eq!(test_seams::close_attempts(), 0);

    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(registry.outstanding().is_empty());
    assert!(test_seams::handle_was_closed(process_raw));
    assert!(test_seams::handle_was_closed(thread_raw));
    assert_eq!(test_seams::close_attempts(), 2);
}

#[test]
fn panic_after_publication_deposits_accountable_lease_without_closing() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(7), ExecControl::new())
        .expect("reservation succeeds");
    let id = pre.custody_id();
    let armed = pre.arm_process_output_slot();
    let process_raw = create_event_raw();
    let thread_raw = create_event_raw();

    test_seams::arm_panic_after_publication();
    let panic = catch_unwind(AssertUnwindSafe(|| {
        let published = match armed.acquire_process(|outputs| {
            write_outputs_ptr(outputs, process_raw, thread_raw);
            true
        }) {
            Ok(published) => published,
            Err(_) => panic!("simulated acquisition success must publish"),
        };
        assert_eq!(published.process_handle(), Some(process_raw));
        assert_eq!(published.thread_handle(), Some(thread_raw));
        test_seams::maybe_panic_after_publication();
        drop(published);
    }));
    assert!(panic.is_err());

    let report = registry
        .status_for_dispatch(dispatch)
        .expect("published entry remains accountable after panic");
    assert_eq!(report.custody_id, id);
    assert_eq!(report.phase, CustodyPhase::Failed);
    assert!(report
        .last_error
        .as_deref()
        .is_some_and(|error| { error.contains("unwind") && error.contains("not reclaimed") }));
    assert_eq!(registry.outstanding().len(), 1);
    assert!(handle_is_open(process_raw));
    assert!(handle_is_open(thread_raw));
    assert_eq!(test_seams::close_attempts(), 0);

    let abandoned = registry.abandon(id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(test_seams::handle_was_closed(process_raw));
    assert!(test_seams::handle_was_closed(thread_raw));
    assert_eq!(test_seams::close_attempts(), 2);
}

#[test]
fn recorded_abandonment_disposes_quarantined_handles_exactly_once() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(8), ExecControl::new())
        .expect("reservation succeeds");
    let id = pre.custody_id();
    let armed = pre.arm_process_output_slot();
    let process_raw = create_event_raw();
    let thread_raw = create_event_raw();

    test_seams::arm_panic_after_acquisition_success();
    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _ = armed.acquire_process(|outputs| {
            write_outputs_ptr(outputs, process_raw, thread_raw);
            true
        });
    }));
    assert!(panic.is_err());
    assert_eq!(
        registry
            .status_for_dispatch(dispatch)
            .expect("retained")
            .phase,
        CustodyPhase::Failed
    );
    assert_eq!(test_seams::close_attempts(), 0);

    let abandoned = registry.abandon(id).expect("first abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(test_seams::handle_was_closed(process_raw));
    assert!(test_seams::handle_was_closed(thread_raw));
    assert_eq!(test_seams::close_attempts(), 2);

    let repeated = registry.abandon(id).expect("recorded abandon report");
    assert_eq!(repeated.phase, CustodyPhase::Abandoned);
    assert_eq!(repeated.custody_id, id);
    assert!(repeated.resources_not_reclaimed);
    assert!(test_seams::handle_was_closed(process_raw));
    assert!(test_seams::handle_was_closed(thread_raw));
    assert_eq!(test_seams::close_attempts(), 2);
}

#[test]
fn unresolved_resource_owner_drop_is_non_destructive() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let raw = create_event_raw();
    let owner = OwnedHandle::from_null_on_failure(raw).expect("valid event handle");
    let lease = WindowsLease {
        process: Some(SettlementHandle::from_owned_handle(owner)),
        ..WindowsLease::empty()
    };
    drop(lease);

    assert!(handle_is_open(raw));
    assert_eq!(test_seams::close_attempts(), 0);

    close_manual(raw);
    assert_eq!(test_seams::close_attempts(), 1);
}

#[test]
fn simulated_acquisition_success_preserves_accountable_ownership() {
    let _fixture = fixture_guard();
    test_seams::reset_close_attempts();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(9), ExecControl::new())
        .expect("reservation succeeds");
    let reservation_id = pre.custody_id();
    let armed = pre.arm_process_output_slot();
    let process_raw = create_event_raw();
    let thread_raw = create_event_raw();

    let published = match armed.acquire_process(|outputs| {
        write_outputs_ptr(outputs, process_raw, thread_raw);
        true
    }) {
        Ok(published) => published,
        Err(_) => panic!("simulated acquisition success must publish"),
    };
    assert_eq!(published.process_handle(), Some(process_raw));
    assert_eq!(published.thread_handle(), Some(thread_raw));
    let running = registry
        .status_for_dispatch(dispatch)
        .expect("dispatch lookup preserved after publication");
    assert_eq!(running.custody_id, reservation_id);
    assert_eq!(running.phase, CustodyPhase::Running);
    assert!(handle_is_open(process_raw));
    assert!(handle_is_open(thread_raw));
    assert_eq!(test_seams::close_attempts(), 0);

    let custody_id = published
        .settle(None, None)
        .expect("residual lease remains observable");
    let failed = wait_for_phase(&registry, dispatch, CustodyPhase::Failed);
    assert_eq!(failed.custody_id, custody_id);
    assert!(failed
        .last_error
        .as_deref()
        .is_some_and(|error| error.contains("not reclaimed")));
    // No cleanup proof exists in 1a: the reclaimer quarantines the lease
    // without closing either handle.
    assert!(handle_is_open(process_raw));
    assert!(handle_is_open(thread_raw));
    assert_eq!(test_seams::close_attempts(), 0);

    let abandoned = registry.abandon(custody_id).expect("abandon report");
    assert_eq!(abandoned.phase, CustodyPhase::Abandoned);
    assert!(abandoned.resources_not_reclaimed);
    assert!(test_seams::handle_was_closed(process_raw));
    assert!(test_seams::handle_was_closed(thread_raw));
    assert_eq!(test_seams::close_attempts(), 2);
}

#[test]
fn protected_handle_close_rejection_retains_then_recovers_after_identity_check() {
    let _fixture = fixture_guard();
    let raw = create_event_raw();
    let mut lease = WindowsLease {
        process: Some(SettlementHandle::from_owned_handle(
            OwnedHandle::from_null_on_failure(raw).expect("event handle"),
        )),
        ..WindowsLease::empty()
    };
    protect_handle(raw, true);
    test_seams::reset_close_attempts();
    let first = catch_unwind(AssertUnwindSafe(|| {
        WindowsBackend.release_reclaimed(&mut lease);
    }));
    assert!(first.is_err(), "rejected close must retain residual lease");
    assert_eq!(lease.process_raw(), Some(raw));
    assert!(handle_is_open(raw));
    assert_eq!(test_seams::close_attempts(), 1);

    protect_handle(raw, false);
    WindowsBackend.release_reclaimed(&mut lease);
    assert_eq!(lease.process_raw(), None);
    assert!(test_seams::handle_was_closed(raw));
    assert_eq!(test_seams::close_attempts(), 2);
}

#[test]
fn missing_or_empty_published_lease_cannot_release_dispatch_without_proof() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    for missing in [true, false] {
        let dispatch = fresh_dispatch();
        let pre = registry
            .reserve_pre_creation(dispatch, ExecutionId(1), ExecControl::new())
            .unwrap();
        let id = pre.custody_id();
        pre.reservation.mark_post_fork();
        let observation = pre.lease.observe();
        assert_eq!(observation.state, BackendObservedState::Residual);
        assert!(!observation.leader_exit_known);
        assert_eq!(observation.live_members, None);
        let published = PublishedProcess {
            lease: (!missing).then_some(pre.lease),
            reservation: Some(pre.reservation),
            deposit: Some(pre.deposit),
        };
        assert_eq!(published.settle(None, None), Some(id));
        let report = wait_for_phase(&registry, dispatch, CustodyPhase::Failed);
        assert!(!report.leader_exit_known);
        assert_eq!(report.live_members, None);
        assert_eq!(report.attempts, u32::from(!missing));
        assert_eq!(registry.abandon(id).unwrap().attempts, report.attempts);
    }
}

#[test]
fn cached_settlement_observation_never_starts_an_attempt() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    let mut pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(1), ExecControl::new())
        .unwrap();
    pre.reservation.mark_post_fork();
    pre.lease.process_proved = true;
    pre.lease.leader_exit_known = true;
    pre.lease.dispose_settled_handles().unwrap();
    let cached = inline_cleanup(Some(&pre.reservation), &mut pre.lease);
    assert_eq!(cached.disposition, BackendDisposition::Reclaimed);
    assert_eq!(pre.lease.observe().state, BackendObservedState::Reclaimed);
    pre.reservation.settle(pre.lease, None, None);
    let report = registry.status_for_dispatch(dispatch).unwrap();
    assert_eq!(report.phase, CustodyPhase::Reclaimed);
    assert_eq!(report.attempts, 0);
}

#[test]
fn inconclusive_revalidation_preserves_open_handle_without_retry() {
    let _fixture = fixture_guard();
    let raw = create_event_raw();
    let mut owner = OwnedHandle::from_null_on_failure(raw).expect("event handle");
    protect_handle(raw, true);
    test_seams::reset_close_attempts();
    let first = owner.try_close_in_place();
    let code = match first {
        HandleCloseOutcome::Rejected { code } => code,
        other => panic!("expected rejected close, got {other:?}"),
    };
    assert_eq!(owner.raw(), Some(raw));
    assert!(handle_is_open(raw));
    assert_eq!(test_seams::close_attempts(), 1);
    test_seams::arm_handle_probe_failure(5);
    assert_eq!(
        owner.try_close_in_place(),
        HandleCloseOutcome::Ambiguous {
            code,
            probe_code: Some(5),
        }
    );
    assert_eq!(owner.raw(), Some(raw));
    assert!(handle_is_open(raw));
    assert_eq!(test_seams::close_attempts(), 1);
    assert_eq!(
        owner.try_close_in_place(),
        HandleCloseOutcome::Ambiguous {
            code,
            probe_code: Some(5),
        }
    );
    assert_eq!(owner.raw(), Some(raw));
    assert!(handle_is_open(raw));
    assert_eq!(test_seams::close_attempts(), 1);
    protect_handle(raw, false);
    owner.forget_without_close();
    close_manual(raw);
    assert!(test_seams::handle_was_closed(raw));
}

#[test]
fn explicit_invalid_handle_revalidation_prevents_stale_close() {
    let _fixture = fixture_guard();
    let raw = create_event_raw();
    let mut owner = OwnedHandle::from_null_on_failure(raw).expect("event handle");
    protect_handle(raw, true);
    test_seams::reset_close_attempts();
    let first = owner.try_close_in_place();
    let code = match first {
        HandleCloseOutcome::Rejected { code } => code,
        other => panic!("expected rejected close, got {other:?}"),
    };
    assert_eq!(owner.raw(), Some(raw));
    assert_eq!(test_seams::close_attempts(), 1);
    protect_handle(raw, false);
    let closed = unsafe { windows_sys::Win32::Foundation::CloseHandle(raw) };
    assert_ne!(closed, 0, "simulate established external invalidation");
    assert_eq!(
        owner.try_close_in_place(),
        HandleCloseOutcome::IdentityLost { code }
    );
    assert_eq!(owner.raw(), None);
    assert_eq!(
        test_seams::close_attempts(),
        1,
        "explicit invalidity must prevent a stale numeric close"
    );
}

#[test]
fn reclaimer_startup_accounting_and_spawn_failure_rollback() {
    let _fixture = fixture_guard();
    let registry = WindowsOwnershipRegistry::fixture();
    let dispatch = fresh_dispatch();
    crate::exec::custody::test_seams::FAIL_RECLAIMER_START.store(true, Ordering::SeqCst);
    let refused = registry.reserve_pre_creation(
        dispatch,
        ExecutionId(dispatch.0),
        ExecControl::new(),
    );
    crate::exec::custody::test_seams::FAIL_RECLAIMER_START.store(false, Ordering::SeqCst);
    assert!(refused.is_err());
    assert!(registry.status_for_dispatch(dispatch).is_none());
    assert_eq!(test_fixture_support::active_reclaimers(), 0);
    assert_eq!(test_fixture_support::active_supervisors(), 0);

    let dispatch = fresh_dispatch();
    let pre = registry
        .reserve_pre_creation(dispatch, ExecutionId(dispatch.0), ExecControl::new())
        .expect("reclaimer startup succeeds");
    assert!(
        test_fixture_support::active_reclaimers() >= 1,
        "reclaimer was accounted before it could escape fixture ownership"
    );
    drop(pre);
    drop(registry);
    test_fixture_support::wait_reclaimers_idle();
    assert_eq!(test_fixture_support::active_reclaimers(), 0);
}

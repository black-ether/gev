use super::*;

#[test]
fn worker_wait_does_not_charge_but_same_poll_redispatch_does() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let mut budget = NonExecutionBudget::new(at(0), TURN_TIMEOUT);

    budget.reconcile(Some(ExecutionTiming { installed: at(110), consumed: None }));
    assert!(!budget.expired(at(500)));
    let first = ExecutionTiming { installed: at(110), consumed: Some(at(500)) };
    budget.reconcile(Some(first));
    assert!(!budget.expired(at(600)));
    budget.reconcile(Some(first));
    assert!(budget.expired(at(690)));

    let second = ExecutionTiming { installed: at(620), consumed: Some(at(1000)) };
    budget.reconcile(Some(second));
    assert!(!budget.expired(at(1069)));
    assert!(budget.expired(at(1070)));
}

#[test]
fn installing_a_worker_after_expiry_does_not_restore_time() {
    let start = Instant::now();
    let now = start + TURN_TIMEOUT;
    let mut budget = NonExecutionBudget::new(start, TURN_TIMEOUT);
    budget.reconcile(Some(ExecutionTiming { installed: now, consumed: None }));
    assert!(budget.expired(now));
}

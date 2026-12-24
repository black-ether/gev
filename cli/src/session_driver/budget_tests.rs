use super::*;

#[test]
fn worker_wait_does_not_charge_but_same_poll_redispatch_does() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let mut budget = NonExecutionBudget::new(at(0), TURN_TIMEOUT);

    budget.reconcile(Some(ExecutionTransition::Installed(at(110))));
    assert!(!budget.expired(at(500)));
    budget.reconcile(Some(ExecutionTransition::Consumed(at(500))));
    assert!(!budget.expired(at(600)));
    budget.reconcile(None);
    assert!(budget.expired(at(690)));

    budget.reconcile(Some(ExecutionTransition::Installed(at(620))));
    budget.reconcile(Some(ExecutionTransition::Consumed(at(1000))));
    assert!(!budget.expired(at(1069)));
    assert!(budget.expired(at(1070)));
}

#[test]
fn installing_a_worker_after_expiry_does_not_restore_time() {
    let start = Instant::now();
    let now = start + TURN_TIMEOUT;
    let mut budget = NonExecutionBudget::new(start, TURN_TIMEOUT);
    budget.reconcile(Some(ExecutionTransition::Installed(now)));
    assert!(budget.expired(now));
}

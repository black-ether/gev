#[test]
fn failed_fixture() {
    let panic=catch_unwind(AssertUnwindSafe(||{
        let _fixture=fixture_guard();
        let r=Arc::new(WindowsOwnershipRegistry::new());
        test_seams::arm_pre_resume_barrier();
        let (_rx,_handle)=spawn_supervisor(r,fresh_dispatch(),e1::fixture_spec(),ExecControl::new());
        wait_pre_resume_barrier_entered();
        panic!("failed fixture");
    }));
    assert!(panic.is_err());
    let _next=fixture_guard();
    eprintln!("R2 after unwind supervisors={} reclaimers={}",test_fixture_support::active_supervisors(),test_fixture_support::active_reclaimers());
}

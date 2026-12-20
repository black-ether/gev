#[test]
fn payloads(){
    for confirmed in [true,false] {
        seam::reset_fixture_state();
        let r=WindowsOwnershipRegistry::new();
        let d=fresh_dispatch();
        let s=spec(&dir(), &["exit","0"]);
        seam::arm_capture_spawn();
        if confirmed {seam::arm_panic_after_acquisition_success();}
        else {seam::arm_cleanup_panic("original in supervision");}
        std::env::set_var("E1_FAULT","query_job_active_processes");
        let err=catch_unwind(AssertUnwindSafe(||execute_process(&r,d,s,ExecControl::new()))).unwrap_err();
        std::env::remove_var("E1_FAULT");
        let cap=seam::captured_spawn().unwrap();
        let p=cap.process as HANDLE;
        let j=cap.job as HANDLE;
        let status=r.status_for_dispatch(d).unwrap();
        let msg=test_payload_message(err.as_ref());
        eprintln!("R2 confirmed={confirmed} original={msg} phase={:?} process={} job={}",status.phase,handle_is_open(p),handle_is_open(j));
        assert!(msg.contains(if confirmed {"after confirmed"} else {"original in supervision"}));
        assert!(handle_is_open(p) && handle_is_open(j));
        let a=r.abandon(status.custody_id).unwrap();
        eprintln!("R2 explicit {:?} process={} job={}",a.phase,handle_is_open(p),handle_is_open(j));
    }
}
#[test]
fn prearm_capture(){
    let r=WindowsOwnershipRegistry::new();
    let d=fresh_dispatch();
    let s=spec(&dir(), &["marker"]);
    let a=s.stdio.stdin_raw().unwrap();
    let b=s.stdio.stdout_raw().unwrap();
    seam::arm_capture_setup_job();
    seam::arm_panic_before_arming();
    seam::arm_panic_before_close();
    let err=catch_unwind(AssertUnwindSafe(||execute_process(&r,d,s,ExecControl::new()))).unwrap_err();
    let j=seam::setup_job_raw().unwrap() as HANDLE;
    let status=r.status_for_dispatch(d).unwrap();
    eprintln!("R2 prearm original={} phase={:?} stdin={} stdout={} job={}",test_payload_message(err.as_ref()),status.phase,handle_is_open(a),handle_is_open(b),handle_is_open(j));
    r.abandon(status.custody_id).unwrap();
    eprintln!("R2 prearm explicit stdin={} stdout={} job={}",handle_is_open(a),handle_is_open(b),handle_is_open(j));
}

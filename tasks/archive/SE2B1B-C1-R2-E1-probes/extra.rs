#[test]
fn job_gap() {
    let r=WindowsOwnershipRegistry::new();
    let d=fresh_dispatch();
    let s=spec(&dir(), &["marker"]);
    let a=s.stdio.stdin_raw().unwrap();
    let b=s.stdio.stdout_raw().unwrap();
    seam::arm_capture_setup_job();
    seam::arm_job_configuration_failure(5);
    seam::arm_panic_before_close();
    let err=catch_unwind(AssertUnwindSafe(|| execute_process(&r,d,s,ExecControl::new()))).unwrap_err();
    let j=seam::setup_job_raw().unwrap() as HANDLE;
    eprintln!("R2 job panic={} status={:?} stdin={} stdout={} job={j:?} query={:?}",test_payload_message(err.as_ref()),r.status_for_dispatch(d),handle_is_open(a),handle_is_open(b),query_job_active_processes(j));
    assert!(r.status_for_dispatch(d).is_none() && query_job_active_processes(j).is_ok());
    close_manual(j);
}
#[test]
fn before_reservation() {
    for secondary in [false,true] {
        let r=WindowsOwnershipRegistry::new();
        let d=fresh_dispatch();
        let s=spec(&dir(), &["marker"]);
        let a=s.stdio.stdin_raw().unwrap();
        let b=s.stdio.stdout_raw().unwrap();
        protect(b,true);
        if secondary {seam::arm_panic_before_close();}
        std::env::set_var("E1_FAULT","before_reservation");
        let err=catch_unwind(AssertUnwindSafe(|| execute_process(&r,d,s,ExecControl::new()))).unwrap_err();
        std::env::remove_var("E1_FAULT");
        eprintln!("R2 secondary={secondary} panic={} status={:?} stdin={} stdout={b:?} open={}",test_payload_message(err.as_ref()),r.status_for_dispatch(d),handle_is_open(a),handle_is_open(b));
        assert!(r.status_for_dispatch(d).is_none() && handle_is_open(b));
        protect(b,false);
        close_manual(b);
        if handle_is_open(a) {close_manual(a);}
    }
}
#[test]
fn callers() {
    let r=WindowsOwnershipRegistry::new();
    let _=r.shutdown(Duration::ZERO);
    let mut held=vec![];
    for i in 0..11 {
        let d=fresh_dispatch();
        let mut s=spec(&dir(), &["marker"]);
        if i==0 {s.application="relative".into();}
        let b=s.stdio.stdout_raw().unwrap();
        protect(b,true);
        let mut out=execute_process(&r,d,s,ExecControl::new());
        assert!(r.status_for_dispatch(d).is_none());
        let owner=out.setup_residual.as_mut().unwrap();
        assert_eq!(owner.child_stdout_raw(),Some(b));
        assert!(owner.dispose().is_err() && owner.has_residual());
        eprintln!("R2 i={i} actual={b:?} {:?} {:?}",out.result.outcome,owner.last_error());
        protect(b,false);
        if i<9 {held.push((out,b));continue;}
        if i==9 {drop(out);} else {let _=catch_unwind(AssertUnwindSafe(move ||{let _owned=out;panic!("caller unwind");}));}
        eprintln!("R2 after drop i={i} open={}",handle_is_open(b));
        assert!(handle_is_open(b));
        close_manual(b);
    }
    assert!(held.iter().all(|(_,b)| handle_is_open(*b)));
    for (mut out,b) in held {let owner=out.setup_residual.as_mut().unwrap();owner.dispose().unwrap();assert!(!owner.has_residual() && !handle_is_open(b));}
    eprintln!("R2 nine simultaneous writers recovered");
}
#[test]
fn native_fail() {
    let r=WindowsOwnershipRegistry::new();
    let d=fresh_dispatch();
    let mut s=spec(&dir(), &["marker"]);
    s.application=dir().join("absent.exe");
    let a=s.stdio.stdin_raw().unwrap();
    let b=s.stdio.stdout_raw().unwrap();
    seam::arm_capture_setup_job();
    seam::arm_panic_before_close();
    let err=catch_unwind(AssertUnwindSafe(||execute_process(&r,d,s,ExecControl::new()))).unwrap_err();
    let j=seam::setup_job_raw().unwrap() as HANDLE;
    let report=r.status_for_dispatch(d).unwrap();
    eprintln!("R2 native panic={} report={report:?} stdin={} stdout={} job={}",test_payload_message(err.as_ref()),handle_is_open(a),handle_is_open(b),handle_is_open(j));
    eprintln!("R2 explicit={:?} stdin={}",r.abandon(report.custody_id),handle_is_open(a));
    close_manual(a);
}
#[test]
fn membership() {
    for code in [0,5] {
        let r=WindowsOwnershipRegistry::new();
        let d=fresh_dispatch();
        let mut x=suspended(&r,d,&dir(),create_private_job().unwrap());
        let l=x.lease.as_mut().unwrap();
        let pair=(l.process_raw(),l.job_raw());
        l.assignment=AssignmentState::AttemptedUnknown;
        if code!=0 {seam::arm_handle_probe_failure(code);}
        std::env::set_var("E1_FAULT","membership");
        let a=WindowsBackend.attempt(l,S);
        std::env::remove_var("E1_FAULT");
        eprintln!("R2 membership {code} {:?} {:?} {:?} handles={pair:?}",a.disposition,l.assignment,a.last_error);
        assert_eq!(pair,(l.process_raw(),l.job_raw()));
        assert!(handle_is_open(pair.0.unwrap()) && handle_is_open(pair.1.unwrap()));
        assert!(!l.process_proved);
        let b=WindowsBackend.attempt(l,S);
        eprintln!("R2 recovered {:?} {:?}",l.assignment,b.disposition);
        assert_eq!(b.disposition,BackendDisposition::Reclaimed);
        x.settle(None,None);
    }
}

from pathlib import Path
src=Path(__file__).resolve().parent
s=(src/"run.py").read_text().split('if "--parallel"')[0]
exec(s.replace("335c6330a10f3e9843a919ec7591065d6e1695d9","68ed32f8264df88093a5448adbcad8a74f9b71d3"))
for name in ["GEV_TMP_DIR","TMP","TEMP"]:
    (work/name).mkdir()
    os.environ[name]=str(work/name)
exe=build()
print("library",sp.run([exe,"--test-threads=1"],timeout=180).returncode,flush=True)
code=base
for sig,extra in [
("let pre = match registry.reserve_pre_creation(dispatch_id, execution_id, control.clone()) {",'if std::env::var("E1_FAULT").as_deref()==Ok("before_reservation"){panic!("pre-reservation");}'),
("fn process_is_in_job(process: HANDLE, job: HANDLE) -> Result<bool, u32> {",'if std::env::var("E1_FAULT").as_deref()==Ok("membership"){return Err(ERROR_INVALID_HANDLE);}'),
]:
    assert code.count(sig)==1
    code=code.replace(sig,extra+sig if sig.startswith("let") else sig+extra)
checks=(src/"checks.rs").read_text().replace('std::env::set_var("E1_FAULT","probe_error");','seam::arm_handle_probe_failure(5);')
checks=checks.replace('let out = execute_process(&r,d,s,ExecControl::new());','let mut out = execute_process(&r,d,s,ExecControl::new());').replace('    close_manual(b);\n    assert!(!alive());','    let owner=out.setup_residual.as_mut().unwrap(); assert_eq!(owner.child_stdout_raw(),Some(b)); owner.dispose().unwrap(); assert!(!owner.has_residual());\n    assert!(!alive());').replace('manual writer','owner writer')
original=(src.parent/"SE2B1B-E1-probes/checks.rs").read_text()
checks+=original[original.index("#[test]\nfn trees"):original.index("fn suspended(")]+original[original.index("#[test]\nfn quota"):original.index("#[test]\nfn panic_unresolved")]
checks+=(src/"extra.rs").read_text()
f.write_text(code.rstrip()[:-1]+'\nmod e1 { use super::*;\n'+checks+'\n}\n}\n',encoding="utf8")
exe=build()
for case in "job_gap before_reservation callers native_fail membership refusal revalidate trees codes_and_inheritance quota restrictive final_gate".split():
    case_dir=work/case
    case_dir.mkdir()
    (case_dir/"fixture.exe").write_bytes((work/"fixture.exe").read_bytes())
    os.environ["E1"]=str(case_dir)
    print("R2",case,run([exe,"--exact","exec::windows::tests::e1::"+case,"--nocapture"],30),flush=True)

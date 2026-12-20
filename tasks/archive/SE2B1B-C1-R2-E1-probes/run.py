"""Run from the repo root on Windows with Python 3.14, Rust and cached deps.
Supply a revision to repeat against a correction. Each run uses a fresh target subdir.
Output is observational. Read E1 lines, panic diagnostics, and test exit codes.
"""
import ctypes as c, _winapi as win, io, json, os, pathlib, subprocess as sp, sys, tarfile, uuid
P=pathlib.Path
src=P(__file__).resolve().parent
rev=sys.argv[1] if len(sys.argv)>1 else "335c6330a10f3e9843a919ec7591065d6e1695d9"
work=P.cwd()/"target"/("e1-"+uuid.uuid4().hex[:10])
work.mkdir(parents=True)
print("revision",sp.check_output(["git","rev-parse",rev],text=True).strip(),work.name,flush=True)
data=sp.check_output(["git","archive",rev,"ai"])
with tarfile.open(fileobj=io.BytesIO(data)) as archive:
    archive.extractall(work,filter="data")
k=c.WinDLL("kernel32",use_last_error=True)
h=c.c_void_p
k.CreateJobObjectW.restype=h
def check(ok):
    if not ok: raise c.WinError(c.get_last_error())
def run(args,seconds=15):
    # Outer job includes the test and all descendants, even before private assignment.
    job=h(k.CreateJobObjectW(None,None))
    check(job)
    limits=(c.c_uint32*36)()  # x64 JOBOBJECT_EXTENDED_LIMIT_INFORMATION
    limits[4]=0x2000
    check(k.SetInformationJobObject(job,9,c.byref(limits),c.sizeof(limits)))
    p,t,_,_=win.CreateProcess(None,sp.list2cmdline(args),None,None,True,4,None,None,sp.STARTUPINFO())
    try:
        if not k.AssignProcessToJobObject(job,h(p)):
            win.TerminateProcess(p,1)
            raise c.WinError(c.get_last_error())
        assert k.ResumeThread(h(t))==1
        if win.WaitForSingleObject(p,seconds*1000)!=0: raise TimeoutError(args)
        return win.GetExitCodeProcess(p)
    finally:
        for handle in (t,p,job.value): win.CloseHandle(handle)
def build():
    cp=sp.run(["cargo","test","--target-dir",str(work/"build"),"--manifest-path",str(work/"ai/Cargo.toml"),"--locked","--offline","--lib","--no-run","--message-format=json"],stdout=sp.PIPE,timeout=360,text=True)
    exe=None
    for line in cp.stdout.splitlines():
        msg=json.loads(line)
        if msg["reason"]=="compiler-message": print(msg["message"]["rendered"])
        if msg.get("executable"): exe=msg["executable"]
    cp.check_returncode()
    assert exe and str(work) in exe
    if "mod e1 {" in f.read_text(encoding="utf8"):
        assert "exec::windows::tests::e1::early: test" in sp.check_output([exe,"--list"],text=True,timeout=10)
    return exe
sp.run(["rustc","--edition=2021",str(src/"fixture.rs"),"-o",str(work/"fixture.exe")],check=True,timeout=90)
os.environ["E1"]=str(work)
os.environ["RUST_BACKTRACE"]="0"
os.environ.pop("RUST_TEST_THREADS",None)
f=work/"ai/src/exec/windows.rs"
base=f.read_text(encoding="utf8")
if "--parallel" in sys.argv:
    exe=build()
    for opts in [["exec::windows::"]]*3+[["exec::windows::","--test-threads=1"],["exec::custody::"],["--test-threads=1"]]:
        print("unmodified",opts,flush=True)
        print("exit",sp.run([exe,*opts],timeout=180).returncode,flush=True)
assert base.rstrip().endswith("}")
def with_tests(code):
    f.write_text(code.rstrip()[:-1]+'\nmod e1 { use super::*;\n'+(src/"checks.rs").read_text(encoding="utf8")+'\n}\n}\n',encoding="utf8")
with_tests(base)
exe=build()
for case in ["early","refusal","panic_unresolved","reclaim","lost","proof","close_error","empty","reduced_rights"]:
    print("E1",case,flush=True)
    case_dir=work/case
    case_dir.mkdir()
    (case_dir/"fixture.exe").write_bytes((work/"fixture.exe").read_bytes())
    os.environ["E1"]=str(case_dir)
    rc=run([exe,"--exact","exec::windows::tests::e1::"+case,"--nocapture"],20)
    print("E1 exit",rc,flush=True)
# Extra fault injection in the scratch build only. No logic change on success paths.
code=base
for sig,insert in [
 ("fn close_handle_once(raw: HANDLE) -> Result<(), HandleCloseError> {",'panic!("E1 panic before CloseHandle");'),
 ("fn exit_code_of_process(handle: HANDLE) -> Result<u32, u32> {","return Err(5);"),
 ("fn terminate_process_handle(handle: HANDLE) -> Result<(), u32> {","return Err(5);"),
 ("fn query_job_active_processes(job: HANDLE) -> Result<u32, u32> {",'panic!("E1 second panic");')]:
    assert code.count(sig)==1
    code=code.replace(sig,sig+'\n    if std::env::var("E1_FAULT").as_deref()==Ok("'+sig.split("(")[0][3:]+'"){'+insert+'}')
sig="fn close_handle_once(raw: HANDLE) -> Result<(), HandleCloseError> {"
code=code.replace(sig,sig+"""
    #[cfg(test)]
    if std::env::var("E1_FAULT").as_deref()==Ok("process_close") && test_seams::captured_spawn().is_some_and(|c| c.process==raw as usize) {panic!("secondary process close");}
""")
sig="fn handle_is_valid(handle: HANDLE) -> bool {"
code=code.replace(sig,sig+'\n    if std::env::var("E1_FAULT").as_deref()==Ok("probe_error"){ unsafe {windows_sys::Win32::Foundation::SetLastError(5);} return false; }')
sig="if need_job_termination && !termination_job_done {"
code=code.replace(sig,sig+'\n                eprintln!("C1 job kill leader_signaled={leader_signaled} active={active:?}");')
with_tests(code)
exe=build()
for case in ["no_code","no_kill","terminal_panic","published_panic","double_panic","emergency_close","isolated_repeat","revalidate","prearm_double"]:
    print("E1 injected",case,flush=True)
    case_dir=work/case
    case_dir.mkdir()
    (case_dir/"fixture.exe").write_bytes((work/"fixture.exe").read_bytes())
    os.environ["E1"]=str(case_dir)
    rc=run([exe,"--exact","exec::windows::tests::e1::"+case,"--nocapture"])
    print("E1 exit",rc,flush=True)

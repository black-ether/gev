# Supply the scratch folder printed by additional.py. Rebuild only the test module.
from pathlib import Path
import sys
src=Path(__file__).resolve().parent
s=(src/"run.py").read_text()
exec(s[:s.index('rev=sys')]+ 'work=P(sys.argv[1]).resolve()\n'+s[s.index('k=c.WinDLL'):s.index('sp.run(["rustc"')])
f=work/"ai/src/exec/windows.rs"
code=f.read_text()
assert "fn payloads()" not in code
a=code.index("fn quota()")
b=code.index("fn restrictive()",a)
q=code[a:b].replace("let mut x = suspended", "let observer=copy_handle(j); let mut x = suspended").replace("query_job_active_processes(j), Ok(0)","query_job_active_processes(observer.raw().unwrap()), Ok(0)").replace("proc.close().unwrap();","proc.close().unwrap(); observer.close().unwrap();")
code=code[:a]+q+code[b:]
sig="fn query_job_active_processes(job: HANDLE) -> Result<u32, u32> {"
code=code.replace(sig,sig+'if std::env::var("E1_FAULT").as_deref()==Ok("query_job_active_processes"){panic!("secondary query");}')
f.write_text(code.rstrip()[:-1]+'\nmod follow {use super::*; use test_seams as seam;\n'+(src/"checks.rs").read_text().split("#[test]")[0].split("use test_seams as seam;")[1]+(src/"payloads.rs").read_text()+'\n}\n}\n')
exe=build()
for case in ["e1::quota","follow::payloads","follow::prearm_capture"]:
    p=work/uuid.uuid4().hex
    p.mkdir()
    (p/"fixture.exe").write_bytes((work/"fixture.exe").read_bytes())
    os.environ["E1"]=str(p)
    print(case,run([exe,"--exact","exec::windows::tests::"+case,"--nocapture"],25))

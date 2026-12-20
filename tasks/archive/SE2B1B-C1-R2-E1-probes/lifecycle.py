# Reuse scratch after follow.py. Schedule another valid fixture between unlock and assertion.
from pathlib import Path
s=Path(__file__).with_name("follow.py").read_text()
exec(s[:s.index('assert "fn payloads')])
code=code.replace("mod e1 { use super::*;",'''mod e1 { use super::*;
pub(super) fn fixture_spec()->WindowsProcessSpec {spec(&dir(),&["exit","0"])}
''')
sig="        drop(fixture);"
assert code.count(sig)==1
code=code.replace(sig,'''
        let (tx_new,rx_new)=mpsc::channel();
        let (release,gate)=mpsc::channel::<()>();
        let next=thread::spawn(move ||{
            let _guard=fixture_guard();
            let r=Arc::new(WindowsOwnershipRegistry::new());
            test_seams::arm_pre_resume_barrier();
            let (_rx,h)=spawn_supervisor(r,fresh_dispatch(),e1::fixture_spec(),ExecControl::new());
            wait_pre_resume_barrier_entered();
            tx_new.send(()).unwrap();
            let _=gate.recv_timeout(Duration::from_secs(5));
            test_seams::release_pre_resume_barrier();
            h.join().unwrap();
        });
        drop(fixture);
        rx_new.recv_timeout(Duration::from_secs(5)).unwrap();
        eprintln!("R2 next fixture owns lock, previous worker finished={} global={}",handle.is_finished(),test_fixture_support::active_supervisors());
        let _hold=(release,next);
''')
f.write_text(code.rstrip()[:-1]+Path(__file__).with_name("lifecycle.rs").read_text()+'\n}\n')
exe=build()
for case in ["failed_fixture","fixture_teardown_cancels_and_joins_active_supervisors"]:
    p=work/uuid.uuid4().hex
    p.mkdir()
    (p/"fixture.exe").write_bytes((work/"fixture.exe").read_bytes())
    os.environ["E1"]=str(p)
    print(case,run([exe,"--exact","exec::windows::tests::"+case,"--nocapture"],35))


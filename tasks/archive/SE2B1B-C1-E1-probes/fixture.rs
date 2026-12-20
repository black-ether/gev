use std::{
    env, fs,
    io::{Read, Write},
    process, thread,
    time::{Duration, Instant},
};
#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(a: usize, b: usize) -> usize;
    fn AssignProcessToJobObject(job: usize, p: usize) -> i32;
    fn GetCurrentProcess() -> usize;
    fn SetEvent(e: usize) -> i32;
}
fn mark(file: &str) {
    let tmp = format!("{file}.tmp");
    fs::write(&tmp, process::id().to_string()).unwrap();
    fs::rename(tmp, file).unwrap();
}
fn main() {
    let args: Vec<_> = env::args().collect();
    let name = args[1].as_str();
    match name {
        "leader" | "child" => {
            if name == "child" {
                unsafe {
                    let j = CreateJobObjectW(0, 0);
                    assert_ne!(j, 0);
                    assert_ne!(AssignProcessToJobObject(j, GetCurrentProcess()), 0);
                }
            }
            let next = if name == "leader" {
                "child"
            } else {
                "grandchild"
            };
            let _child = process::Command::new(env::current_exe().unwrap())
                .arg(next)
                .spawn()
                .unwrap();
        }
        "event" => {
            let value = args[2].parse().unwrap();
            let ok = unsafe { SetEvent(value) };
            if args.len() > 3 {
                let mut bytes = vec![];
                assert_eq!(std::io::stdin().read_to_end(&mut bytes).unwrap(), 0);
                print!("stdin-eof:stdout");
                std::io::stdout().flush().unwrap();
                eprint!(":stderr");
            }
            process::exit(if ok == 0 { 11 } else { 12 });
        }
        "exit" => process::exit(args[2].parse::<u32>().unwrap() as i32),
        "marker" => {
            mark(name);
            return;
        }
        "grandchild" | "filler" => (),
        _ => panic!(),
    }
    mark(name);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(12) {
        if name == "leader" && std::path::Path::new("go").exists() {
            process::exit(27);
        }
        thread::sleep(Duration::from_millis(3));
    }
    process::exit(99);
}

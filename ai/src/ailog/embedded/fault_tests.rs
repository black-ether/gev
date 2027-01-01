use super::*;
use std::sync::mpsc::SyncSender;
use std::thread;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Point {
    Create,
    WriteSide,
    FlushSide,
    CloseSide,
    Short,
    Zero,
    Torn,
    FlushLine,
    CloseEvents,
    Panic,
    Stall,
}
use Point::*;

struct Gate {
    at: Point,
    entered: SyncSender<()>,
    release: Receiver<()>,
    fired: bool,
}
impl Gate {
    fn hit(&mut self, at: Point) -> bool {
        if at != self.at || self.fired {
            return false;
        }
        self.fired = true;
        self.entered.send(()).unwrap();
        if at == Stall {
            loop {
                thread::park()
            }
        }
        self.release.recv_timeout(WAIT).unwrap();
        true
    }
}
type Hook = Arc<Mutex<Gate>>;
struct Script {
    gate: Hook,
    data: Arc<Mutex<Vec<u8>>>,
    payload: bool,
}
fn full() -> io::Error {
    io::ErrorKind::StorageFull.into()
}
impl Write for Script {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut gate = self.gate.lock().unwrap();
        if self.payload {
            if gate.hit(WriteSide) {
                return Err(full());
            }
        } else {
            gate.hit(Stall);
            if gate.hit(Panic) {
                panic!("writer fault")
            }
            if gate.hit(Zero) {
                return Ok(0);
            }
            if !self.data.lock().unwrap().is_empty() && gate.hit(Torn) {
                return Err(full());
            }
            gate.hit(Short);
        }
        let n = bytes.len().min(7);
        self.data.lock().unwrap().extend_from_slice(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self
            .gate
            .lock()
            .unwrap()
            .hit(if self.payload { FlushSide } else { FlushLine })
        {
            return Err(full());
        }
        Ok(())
    }
}
impl Destination for Script {
    type Sidecar = Self;
    fn create_sidecar(&mut self, _: &str) -> io::Result<Self> {
        if self.gate.lock().unwrap().hit(Create) {
            return Err(DENIED.into());
        }
        Ok(Self {
            gate: self.gate.clone(),
            data: Arc::default(),
            payload: true,
        })
    }
    fn close_sidecar(&mut self, file: Self) -> io::Result<()> {
        let v: Value = serde_json::from_slice(&file.data.lock().unwrap()).unwrap();
        assert!(v == json!({}) || v["partial"] == true);
        if self.gate.lock().unwrap().hit(CloseSide) {
            return Err(io::ErrorKind::QuotaExceeded.into());
        }
        Ok(())
    }
    fn events(&mut self) -> &mut dyn Write {
        self
    }
    fn finish(self) -> io::Result<()> {
        if self.gate.lock().unwrap().hit(CloseEvents) {
            return Err(full());
        }
        Ok(())
    }
}

fn exercise(at: Point, busy: &'static AtomicBool) {
    let (entered, wait) = mpsc::sync_channel(1);
    let (release, resume) = mpsc::sync_channel(1);
    let (exit, done) = mpsc::sync_channel(1);
    let data = Arc::<Mutex<Vec<u8>>>::default();
    let storage = Script {
        gate: Arc::new(Mutex::new(Gate {
            at,
            entered,
            release: resume,
            fired: false,
        })),
        data: data.clone(),
        payload: false,
    };
    let errors = Arc::<AtomicU64>::default();
    let count = errors.clone();
    let pipe = launch_with(
        busy,
        WAIT,
        move || Some(("fixture".into(), storage)),
        move |s, rx| drain(s, rx, &count, &Arc::default()),
        |b, f| {
            b.spawn(move || {
                let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_ok();
                exit.send(ok).unwrap()
            })
            .map(drop)
        },
    )
    .unwrap();
    let (log, receipt) = state::attach(&new_session_id(), pipe, errors, Arc::default(), || {
        Some((vec![], json!({})))
    })
    .unwrap();
    let l = producer(&log).ledger.clone();
    let mut session = crate::session::Session::new();
    session.attach_logger(log.clone()).unwrap();
    log.turn_start(
        1,
        "q",
        &TargetInfo {
            kind: "document",
            ranges: vec![],
            breadcrumb: String::new(),
        },
        Value::Null,
    );
    log.request_start(1, 1, b"{}", "p", "m", "url");
    if at != CloseEvents {
        wait.recv_timeout(WAIT).unwrap();
        assert!(l.lock().unwrap().regular.slots >= 1);
        assert!(busy.load(Ordering::Acquire));
        if matches!(at, Create | WriteSide | FlushSide | CloseSide) {
            assert_eq!(events(&data.lock().unwrap()).len(), 2);
        }
    }
    let other = log.clone();
    thread::spawn(move || {
        other.add_secret(Some("new key"));
        other.metadata_update(Some("new key"));
    })
    .join()
    .unwrap();
    let (_tx, rx) = mpsc::channel();
    let flag = Arc::new(AtomicBool::new(false));
    session.install_request(rx, flag.clone());
    session.stage_logged_request(1, 1);
    assert!(session.cancel().answer_had_text);
    assert!(flag.load(Ordering::Acquire));
    assert!(!log.request_end(end(1)));
    drop(session);
    if at == Stall {
        let before = Instant::now();
        assert_eq!(receipt.close(before + WAIT), RecordingStatus::Timeout);
        assert!(before.elapsed() < Duration::from_secs(1));
        drop(log);
        assert!(busy.load(Ordering::Acquire));
        assert!(l.lock().unwrap().regular.slots > 0);
        return;
    }
    if at == CloseEvents {
        log.session_end();
        wait.recv_timeout(WAIT).unwrap();
    }
    if at == Short {
        // Drop the last producer while the writer is inside write().
        drop(log);
    } else {
        log.session_end();
        drop(log)
    }
    release.send(()).unwrap();
    assert_eq!(done.recv_timeout(WAIT).unwrap(), at != Panic);
    assert!(done.try_recv().is_err());
    assert!(!busy.load(Ordering::Acquire));
    let expected = match at {
        Short => RecordingStatus::Complete,
        Create | WriteSide | FlushSide | CloseSide => RecordingStatus::Degraded,
        _ => RecordingStatus::Failed,
    };
    assert_eq!(receipt.close(Instant::now() + WAIT), expected);
    empty(&l);
    let bytes = data.lock().unwrap();
    match at {
        Zero | Panic => assert!(bytes.is_empty()),
        Torn => assert_eq!(bytes.len(), 7),
        FlushLine => assert_eq!(events(&bytes).len(), 1),
        _ => {
            let rows = events(&bytes);
            assert_eq!(rows.len(), 7);
            assert_eq!(rows[3]["title"], "[redacted]");
            assert_eq!(rows[4]["outcome"], "cancelled");
            assert_eq!(rows[6]["kind"], "session_end");
            if expected == RecordingStatus::Degraded {
                assert_eq!(rows[6]["log_errors"], 1);
                for row in &rows[2..] {
                    assert_eq!(row["first_loss_seq"],3);
                    assert_eq!(row["payload_write_failures"],1);
                    assert_eq!(row["omitted_payloads"],1);
                    assert_eq!(row["recording_incomplete"],true);
                }
                assert_eq!(rows[2].get("payload"), Some(&Value::Null));
                assert_eq!(rows[2]["payload_omitted"], "storage");
                assert!(rows[2].get("sha256").is_none());
            }
        }
    }
}
#[test]
fn fault_matrix() {
    static BUSY: AtomicBool = AtomicBool::new(false);
    for at in [
        Create,
        WriteSide,
        FlushSide,
        CloseSide,
        Short,
        Zero,
        Torn,
        FlushLine,
        CloseEvents,
        Panic,
    ] {
        exercise(at, &BUSY)
    }
}

#[test]
fn permanent_stall_watchdog() {
    const CHILD: &str = "GEV_AILOG_STALL_CHILD";
    if std::env::var_os(CHILD).is_some() {
        static BUSY: AtomicBool = AtomicBool::new(false);
        exercise(Stall, &BUSY);
        return;
    }
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("ailog::embedded::verification::fault_tests::permanent_stall_watchdog")
        .arg("--exact")
        .env(CHILD, "1")
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        if start.elapsed() > WAIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("writer stall reached the producer")
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn link_dir(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let c = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(c.status.success(), "{c:?}")
    }
}
#[test]
fn path_substitution_and_existing_files_are_never_followed() {
    use std::fs;
    let tmp = crate::temp::TestDir::new("links");
    let base = root(&tmp);
    let outside = base.join("other");
    fs::create_dir(&outside).unwrap();
    let sentinel = outside.join("sentinel");
    fs::write(&sentinel, b"unchanged").unwrap();
    let link = base.join("alias");
    link_dir(&outside, &link);
    assert!(Files::open(&link.join("logs"), "session").is_err());
    assert!(Files::open(&link, "session").is_err());
    assert!(Files::open(&base, "alias").is_err());
    let (dir, mut files) = Files::open(&base.join("logs"), "session").unwrap();
    let payloads = dir.join("payloads");
    fs::hard_link(&sentinel, payloads.join("a.txt")).unwrap();
    assert!(files.payload("a.txt", b"leak").is_err());
    let swap = base.join("moved");
    #[cfg(unix)]
    {
        fs::rename(&payloads, &swap).unwrap();
        link_dir(&outside, &payloads);
        files.payload("b.txt", b"inside").unwrap();
        assert_eq!(fs::read(swap.join("b.txt")).unwrap(), b"inside");
        fs::rename(base.join("logs"), base.join("prior")).unwrap();
        link_dir(&outside, &base.join("logs"));
        assert!(Files::open(&base.join("logs"), "new").is_err());
    }
    #[cfg(windows)]
    {
        assert!(fs::rename(&payloads, &swap).is_err());
        assert!(fs::rename(base.join("logs"), &swap).is_err());
        for invalid in [
            "CON",
            "Nul.txt",
            "alias.",
            "dir ",
            "LPT1",
            "file:stream",
            "SHORT~1",
        ] {
            assert!(Files::open(&base.join(invalid), "new").is_err());
        }
        for bad in [r"\\?\C:\logs", r"\\server\logs", r"C:logs", r"\logs"] {
            assert!(Files::open(Path::new(bad), "new").is_err());
        }
    }
    drop(files);
    assert_eq!(fs::read(&sentinel).unwrap(), b"unchanged");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
}
#[test]
fn concurrent_private_creation_and_live_readers() {
    let tmp = crate::temp::TestDir::new("live");
    let base = root(&tmp).join("new").join("base");
    {
        let gate = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for name in ["one", "two"] {
                let gate = &gate;
                let base = &base;
                scope.spawn(move || {
                    gate.wait();
                    let (dir, mut files) = Files::open(base, name).unwrap();
                    files.events().write_all(b"{}\n").unwrap();
                    files.events().flush().unwrap();
                    assert_eq!(std::fs::read(dir.join("events.jsonl")).unwrap(), b"{}\n");
                    let opened = files.create_sidecar("live.txt").unwrap();
                    for f in [
                        files.native.as_ref().unwrap().parent(),
                        files.payloads.as_ref().unwrap(),
                        &files.events,
                        &opened,
                    ] {
                        #[cfg(unix)]
                        {
                            use std::os::unix::{fs::MetadataExt, io::AsRawFd};
                            let md = f.metadata().unwrap();
                            assert_eq!(md.mode() & 0o7777, if md.is_dir() { 0o700 } else { 0o600 });
                            assert_eq!(
                                unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETFD) },
                                libc::FD_CLOEXEC
                            );
                        }
                        #[cfg(windows)]
                        {
                            use std::os::windows::io::AsRawHandle;
                            use windows_sys::Win32::Foundation::{
                                GetHandleInformation, HANDLE_FLAG_INHERIT,
                            };
                            let mut flags = 0;
                            assert_ne!(
                                unsafe { GetHandleInformation(f.as_raw_handle(), &mut flags) },
                                0
                            );
                            assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
                            assert!(crate::gevcard::winacl::RecordingAcl::new()
                                .unwrap()
                                .verifies(f.as_raw_handle(), true, false))
                        }
                    }
                    files.close_sidecar(opened).unwrap();
                    assert_eq!(std::fs::read(dir.join("payloads/live.txt")).unwrap(), b"");
                });
            }
        });
    }
}
#[test]
fn unsafe_base_rejected_existing_base_unchanged() {
    let tmp = crate::temp::TestDir::new("insecure");
    let base = root(&tmp).join("logs");
    std::fs::create_dir(&base).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();
        drop(Files::open(&base, "safe").unwrap());
        assert_eq!(base.metadata().unwrap().mode() & 0o777, 0o755);
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(Files::open(&base, "denied").is_err());
        assert_eq!(base.metadata().unwrap().mode() & 0o777, 0o777);
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    #[cfg(windows)]
    {
        let acl = |args: &[&str]| {
            let o = std::process::Command::new("icacls")
                .arg(&base)
                .args(args)
                .output()
                .unwrap();
            assert!(o.status.success(), "{o:?}");
            o.stdout
        };
        let before = acl(&[]);
        drop(Files::open(&base, "safe").unwrap());
        assert_eq!(acl(&[]), before);
        let unsafe_base = base.join("unsafe");
        std::fs::create_dir(&unsafe_base).unwrap();
        let result = std::process::Command::new("icacls")
            .arg(&unsafe_base)
            .args(["/grant", "*S-1-5-32-545:(W)"])
            .output()
            .unwrap();
        assert!(result.status.success());
        assert!(Files::open(&unsafe_base, "denied").is_err());
        assert!(!unsafe_base.join("denied").exists());
    }
}

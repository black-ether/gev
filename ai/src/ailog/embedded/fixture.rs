//! Per-writer fault controls for host composition tests using private files.
use super::*;

pub struct RecordingFault {
    point: String,
    effect: Option<Effect>,
}

enum Effect {
    Pause(SyncSender<()>, Receiver<()>),
    Fail,
    Tear,
}

impl RecordingFault {
    pub fn paused(point: &str) -> (Self, Receiver<()>, mpsc::Sender<()>) {
        let (entered, seen) = mpsc::sync_channel(1);
        let (release, gate) = mpsc::channel();
        (
            Self {
                point: point.into(),
                effect: Some(Effect::Pause(entered, gate)),
            },
            seen,
            release,
        )
    }

    pub fn failed(point: &str) -> Self {
        Self {
            point: point.into(),
            effect: Some(Effect::Fail),
        }
    }

    pub fn torn(point: &str) -> Self {
        Self {
            point: point.into(),
            effect: Some(Effect::Tear),
        }
    }

    fn hit(&mut self) -> io::Result<bool> {
        match self.effect.take() {
            Some(Effect::Pause(entered, gate)) => {
                let _ = entered.send(());
                let _ = gate.recv();
                Ok(false)
            }
            Some(Effect::Fail) => Err(io::ErrorKind::StorageFull.into()),
            Some(Effect::Tear) => Ok(true),
            None => Ok(false),
        }
    }
}

struct FaultFiles {
    files: Files,
    fault: RecordingFault,
    torn: bool,
}

impl Write for FaultFiles {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.torn {
            return Err(io::ErrorKind::StorageFull.into());
        }
        if self.fault.effect.is_some() && bytes.starts_with(b"{\"ts\":") {
            let kind = std::str::from_utf8(bytes)
                .ok()
                .and_then(|text| text.split_once("\"kind\":\""))
                .and_then(|(_, rest)| rest.split_once('"'))
                .map(|(kind, _)| kind);
            if kind == Some(self.fault.point.as_str()) && self.fault.hit()? {
                self.torn = true;
                return self.files.events.write(&bytes[..bytes.len() / 2]);
            }
        }
        self.files.events.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.fault.point == "flush" {
            self.fault.hit()?;
        }
        self.files.events.flush()
    }
}

impl Destination for FaultFiles {
    type Sidecar = File;

    fn create_sidecar(&mut self, name: &str) -> io::Result<File> {
        if self.fault.point == "sidecar"
            || self.fault.point.strip_prefix("sidecar:").is_some_and(|suffix| name.ends_with(suffix))
        {
            self.fault.hit()?;
        }
        self.files.create_sidecar(name)
    }

    fn close_sidecar(&mut self, file: File) -> io::Result<()> {
        self.files.close_sidecar(file)
    }

    fn prepare_finish(&mut self) {
        self.files.prepare_finish()
    }

    fn events(&mut self) -> &mut dyn Write {
        self
    }

    fn finish(mut self) -> io::Result<()> {
        if self.fault.point == "finish" {
            self.fault.hit()?;
        }
        self.files.finish()
    }
}

pub fn bootstrap_recording_fixture(
    base: &Path,
    id: &str,
    mut fault: RecordingFault,
    produce: impl FnOnce() -> Option<(Vec<Option<String>>, Value)>,
) -> Option<(Arc<AiLogger>, RecordingClose)> {
    let base = base.to_owned();
    let name = format!("{}-{id}", dir_stamp(SystemTime::now()));
    let errors = Arc::new(AtomicU64::new(0));
    let sink_errors = errors.clone();
    let first_error: super::FirstError = Arc::new(Mutex::new(None));
    let sink_first_error = first_error.clone();
    let pipe = launch(
        &BUSY,
        READY,
        move || {
            if fault.point == "readiness" {
                fault.hit().ok()?;
            }
            let (dir, files) = Files::open(&base, &name).ok()?;
            Some((
                dir,
                FaultFiles {
                    files,
                    fault,
                    torn: false,
                },
            ))
        },
        move |files, rx| drain(files, rx, &sink_errors, &sink_first_error),
    )?;
    state::attach(id, pipe, errors, first_error, produce)
}

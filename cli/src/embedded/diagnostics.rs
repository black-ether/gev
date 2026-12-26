//! Best effort only. The detached writer can block forever without holding a
//! standard stream lock, the driver, or a reference to the platform owner.
use std::fs::File;
use std::io::{self, Write};
use std::panic::{self, PanicHookInfo};
use std::sync::{Arc, mpsc::{self, Receiver, SyncSender}};
use std::time::{Duration, Instant};

use gev_ai::exec::RetirementSummary;
use gev_ai::session::{Outcome, Session};

pub(crate) const MAX_BYTES: usize = 4096;
const FLUSH: Duration = Duration::from_millis(100);
const NOTES: usize = 8;

pub(crate) fn duplicate() -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        Ok(io::stderr().as_fd().try_clone_to_owned()?.into())
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        Ok(io::stderr().as_handle().try_clone_to_owned()?.into())
    }
    #[cfg(not(any(unix, windows)))]
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) struct Diagnostics {
    normal: Arc<SyncSender<String>>,
    urgent: SyncSender<String>,
    ack: Receiver<bool>,
}

impl Diagnostics {
    pub(crate) fn stderr() -> Option<Self> {
        Self::start(duplicate().ok()?).ok()
    }

    pub(crate) fn start(mut output: impl Write + Send + 'static) -> io::Result<Self> {
        let (normal, notes) = mpsc::sync_channel::<String>(NOTES);
        let (urgent, final_note) = mpsc::sync_channel::<String>(1);
        let (done, ack) = mpsc::channel();
        std::thread::Builder::new()
            .name("embedded-stderr".into())
            .spawn(move || {
                // Closing normal wakes recv even when the final slot is empty.
                loop {
                    let note = notes.recv();
                    if let Ok(summary) = final_note.try_recv() {
                        let _ = done.send(
                            output
                                .write_all(summary.as_bytes())
                                .and_then(|_| output.flush())
                                .is_ok(),
                        );
                        return;
                    }
                    let Ok(note) = note else {
                        let _ = done.send(output.flush().is_ok());
                        return;
                    };
                    if output.write_all(note.as_bytes()).is_err() {
                        return;
                    }
                }
            })?;
        Ok(Self {
            normal: Arc::new(normal),
            urgent,
            ack,
        })
    }

    pub(crate) fn submit(&self, note: &str) {
        if note.len() <= MAX_BYTES {
            let _ = self.normal.try_send(note.to_owned());
        }
    }

    pub(crate) fn panic_hook(sink: Option<&Self>) -> PanicHook {
        let sender = sink.map(|sink| Arc::downgrade(&sink.normal));
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |_| {
            if let Some(sender) = sender.as_ref().and_then(|sender| sender.upgrade()) {
                let _ = sender.try_send("gev: a failure occurred during the shell-aware ask\n".into());
            }
        }));
        PanicHook(Some(previous))
    }

    pub(crate) fn shell_batch(
        &self,
        batch: &[Outcome],
        session: &Session,
        live: bool,
    ) {
        for item in batch {
            match item {
                Outcome::ExecutionRefused { execution_id, reason } => {
                    let reason = session.diagnostic_field(reason, 512);
                    self.submit(&format!("gev: shell execution {} refused: {}\n", execution_id.0, reason.text));
                }
                Outcome::ExecutionCompleted { execution_id, .. } if !live => {
                    if let Some(result) = session.retirement_summary_for(*execution_id) {
                        self.shell_result(&result);
                    }
                }
                Outcome::Notice(text) => self.submit(&format!("gev: {text}\n")),
                Outcome::Disconnected => self.submit("gev: the provider request ended unexpectedly\n"),
                _ => {}
            }
        }
    }

    pub(crate) fn shell_result(&self, result: &RetirementSummary) {
        // Routine dispatch and completion details live in the session
        // recording. Terminal output carries only a failure or incomplete
        // cleanup; a clean zero-exit execution is silent here.
        if result.outcome == "exited"
            && result.exit_code == Some(0)
            && result.cleanup == "complete"
        {
            return;
        }
        let mut status = match (result.outcome, result.exit_code, result.signal) {
            ("exited", Some(code), _) => format!("exited with exit {code}"),
            ("signalled", _, Some(signal)) => format!("signalled, signal {signal}"),
            ("timed_out", _, _) => "timed out".to_string(),
            ("cancelled", _, _) => "cancelled".to_string(),
            ("spawn_failed", _, _) => "spawn failed".to_string(),
            ("uncertain", _, _) => "execution outcome uncertain".to_string(),
            (outcome, _, _) => outcome.replace('_', " "),
        };
        if result.cleanup != "complete" {
            status.push_str(&format!(", cleanup {}", result.cleanup.replace('_', " ")));
        }
        self.submit(&format!("gev: shell execution {status}\n"));
    }

    pub(crate) fn begin_close(self, summary: Option<String>) -> Option<DiagnosticReceipt> {
        if let Some(text) = summary {
            if text.len() > MAX_BYTES || self.urgent.try_send(text).is_err() {
                return None;
            }
        }
        drop(self.normal);
        Some(DiagnosticReceipt(self.ack))
    }

    pub(crate) fn finish_note(sink: Option<Self>, note: String) {
        let window = FlushWindow(Instant::now());
        if let Some(receipt) = sink.and_then(|sink| sink.begin_close(Some(note))) {
            receipt.wait(window.remaining());
        }
    }
}

type Hook = Box<dyn Fn(&PanicHookInfo<'_>) + Send + Sync + 'static>;

pub(crate) struct PanicHook(Option<Hook>);

impl Drop for PanicHook {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take().filter(|_| !std::thread::panicking()) {
            panic::set_hook(previous);
        }
    }
}

pub(crate) struct DiagnosticReceipt(Receiver<bool>);

impl DiagnosticReceipt {
    pub(crate) fn wait(self, remaining: Duration) -> bool {
        self.0.recv_timeout(remaining).unwrap_or(false)
    }
}

/// Both final acknowledgements share this start.
pub(crate) struct FlushWindow(pub Instant);
impl FlushWindow {
    pub(crate) fn remaining(&self) -> Duration {
        self.remaining_at(Instant::now())
    }

    fn remaining_at(&self, now: Instant) -> Duration {
        FLUSH.saturating_sub(now.saturating_duration_since(self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_window_still_checks_ready_receipts() {
        let start = Instant::now();
        let window = FlushWindow(start);
        assert_eq!(window.remaining_at(start), Duration::from_millis(100));
        assert_eq!(window.remaining_at(start + Duration::from_millis(67)), Duration::from_millis(33));
        let expired = window.remaining_at(start + Duration::from_millis(100));
        assert_eq!(expired, Duration::ZERO);
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(true).unwrap();
        assert!(DiagnosticReceipt(rx).wait(expired));
        let (_tx, rx) = mpsc::sync_channel(1);
        assert!(!DiagnosticReceipt(rx).wait(expired));
    }

    #[test]
    fn duplicate_is_private() {
        let file = duplicate().unwrap();
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFD) };
            assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};
            let mut flags = 0;
            assert_ne!(
                unsafe { GetHandleInformation(file.as_raw_handle(), &mut flags) },
                0
            );
            assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
        }
    }

    #[test]
    fn stalled_writer_cannot_take_final_slot_or_extend_window() {
        struct Stall(SyncSender<String>, Receiver<()>);
        impl Write for Stall {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.send(String::from_utf8(b.to_vec()).unwrap()).unwrap();
                let _ = self.1.recv();
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (entered, written) = mpsc::sync_channel(2);
        let (release, gate) = mpsc::channel();
        let sink = Diagnostics::start(Stall(entered, gate)).unwrap();
        sink.submit("first");
        assert_eq!(
            written.recv_timeout(Duration::from_secs(5)).unwrap(),
            "first"
        );
        for _ in 0..NOTES {
            sink.submit("queued");
        }
        sink.submit("lost");
        let window = FlushWindow(Instant::now());
        assert!(!sink
            .begin_close(Some("urgent".into()))
            .unwrap()
            .wait(window.remaining()));
        assert_eq!(window.remaining(), Duration::ZERO);
        drop(release);
        assert_eq!(
            written.recv_timeout(Duration::from_secs(5)).unwrap(),
            "urgent"
        );
    }
}

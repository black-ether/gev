//! Embedded-only transport. Only the writer constructs or destroys storage.
use super::*;
use std::sync::{atomic::AtomicBool, mpsc::{self, Receiver, SyncSender}};

const READY: Duration = Duration::from_millis(100);
const SLOTS: usize = 64;
static BUSY: AtomicBool = AtomicBool::new(false);

struct Permit(&'static AtomicBool);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct Pipe<T> {
    sender: SyncSender<T>,
    done: Receiver<bool>,
    dir: PathBuf,
}

// A successful send of readiness does not authorize recording. Only the
// caller can accept, and it owns the sole sender until that decision.
fn launch<T: Send + 'static, S>(
    busy: &'static AtomicBool,
    budget: Duration,
    open: impl FnOnce() -> Option<(PathBuf, S)> + Send + 'static,
    drain: impl FnOnce(S, Receiver<T>) -> bool + Send + 'static,
) -> Option<Pipe<T>> {
    busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok()?;
    let permit = Permit(busy);
    let (sender, rx) = mpsc::sync_channel(SLOTS);
    let (ready, start) = mpsc::sync_channel(1);
    let (finish, done) = mpsc::sync_channel(1);
    let abandoned = Arc::new(AtomicBool::new(false));
    let late = abandoned.clone();
    let before = Instant::now();
    let worker = std::thread::Builder::new()
        .name("ailog".into())
        .stack_size(1024 * 1024)
        .spawn(move || {
            let Some((dir, storage)) = open() else { return };
            if late.load(Ordering::Acquire) || ready.send(dir).is_err() {
                return;
            }
            let ok = drain(storage, rx);
            drop(permit);
            let _ = finish.send(ok);
        }).ok()?;
    drop(worker);
    let dir = start.recv_timeout(budget.saturating_sub(before.elapsed()));
    if dir.is_err() || before.elapsed() >= budget {
        abandoned.store(true, Ordering::Release);
        return None;
    }
    Some(Pipe { sender, done, dir: dir.ok()? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_is_exclusive_and_drains_after_disconnect() {
        static BUSY: AtomicBool = AtomicBool::new(false);
        let start = || launch(&BUSY, Duration::from_secs(2),
            || Some(("private".into(), std::thread::current().id())),
            |id, rx| id == std::thread::current().id() && rx.into_iter().eq([1, 2]));
        let p = start().unwrap();
        assert_eq!(p.dir, Path::new("private"));
        assert!(start().is_none());
        p.sender.try_send(1).unwrap();
        p.sender.try_send(2).unwrap();
        drop(p.sender);
        assert_eq!(p.done.recv_timeout(Duration::from_secs(2)), Ok(true));
        assert!(!BUSY.load(Ordering::Acquire));
    }
}

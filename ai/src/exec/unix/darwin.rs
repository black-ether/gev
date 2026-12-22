//! Bound the *forked* table. Neither a short PROC_PIDLISTFDS fill nor
//! a later allocation limit bounds it. In particular fdalloc can drop
//! the lock to grow the table with an already sampled limit.
//!
//! XNU xnu-11417.140.69, bsd/kern/kern_descrip.c, fdt_fork:
//! the child gets its own array covering every copied slot. A pending
//! allocation is either copied within that array or absent. Closing
//! descriptors does not shrink it. proc_info.c, proc_pidbsdinfo,
//! exports this capacity (fd_nfiles, NOT fd_nfiles_open) as pbi_nfiles.
//! No assumption about limits, density or the parent's later activity.
//!
//! Requires those Darwin semantics and the existing controlled fork
//! child: no foreign child hooks creating inheritable descriptors or
//! tampering with executor fds. Our only child allocations are dup2 to
//! 0/1/2. No libproc call, allocation or lock in the child.

use super::{child_errno, make_pipe, write_child_error, ExecControl, Fd, STAGE_CLOSE_FDS};
use std::mem;
use std::time::Instant;

// Fixed work budget, independent of tunable system and process limits.
// Reject larger tables intact, never truncate the sweep.
const MAX_SLOTS: i32 = 65_536;

fn checked_bound(pid: i32, bytes: i32, info: &libc::proc_bsdinfo) -> Option<i32> {
    if bytes != mem::size_of::<libc::proc_bsdinfo>() as i32 || info.pbi_pid != pid as u32 {
        return None;
    }
    let bound = i32::try_from(info.pbi_nfiles).ok()?;
    (4..=MAX_SLOTS).contains(&bound).then_some(bound)
}

pub(super) struct BoundPipe {
    read: Fd,
    write: Fd,
}

impl BoundPipe {
    pub(super) fn new() -> Result<Self, String> {
        let (read, write) = make_pipe()?;
        Ok(Self { read, write })
    }

    pub(super) fn ends(&self) -> (i32, i32) {
        (self.read.raw(), self.write.raw())
    }

    // Called only by the parent after adopting the fork. One fixed-size
    // query and one atomic write to an empty pipe, never a wait for the
    // child. Keep our reader through write to preclude SIGPIPE even if
    // the child has already exited.
    pub(super) fn send_unless_stopped(
        self,
        pid: i32,
        control: &ExecControl,
        deadline: Option<Instant>,
    ) -> Option<Fd> {
        let mut info: libc::proc_bsdinfo = unsafe { mem::zeroed() };
        let len = mem::size_of::<libc::proc_bsdinfo>() as i32;
        let bytes = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                len,
            )
        };
        #[cfg(feature = "test-support")]
        let bytes = test_hooks::query_result(bytes, control, deadline);
        // Both conditions are monotonic. Leave the child blocked before
        // exec while the existing supervisor observes the stop, selects
        // cancellation before expiry and cleans up the owned leader.
        // Keep only our CLOEXEC writer until settlement, never the gate.
        // Closing it now would manufacture a stage-8 EOF failure.
        if control.is_cancelled() || deadline.is_some_and(|end| Instant::now() >= end) {
            return Some(self.write);
        }
        let bound = checked_bound(pid, bytes, &info)?;
        // A failed or short write results in EOF or a short read.
        unsafe {
            libc::write(
                self.write.raw(),
                (&bound as *const i32).cast(),
                mem::size_of::<i32>(),
            );
        }
        None
    }
}

// The child cannot exec until the parent has measured its table.
// Use a separate CLOEXEC channel: stdin stays EOF and the existing
// eight-byte child-to-parent error handshake is untouched.
pub(super) unsafe fn receive((read, write): (i32, i32), error_write: i32) -> i32 {
    if libc::close(write) != 0 {
        write_child_error(error_write, STAGE_CLOSE_FDS, child_errno());
    }
    let mut bound = 0i32;
    let size = mem::size_of::<i32>();
    let n = libc::read(read, (&mut bound as *mut i32).cast(), size);
    if n != size as isize || bound <= read.max(write).max(error_write) || bound > MAX_SLOTS {
        write_child_error(error_write, STAGE_CLOSE_FDS, libc::EIO);
    }
    if libc::close(read) != 0 {
        write_child_error(error_write, STAGE_CLOSE_FDS, child_errno());
    }
    bound
}

// F_SETFD is async-signal-safe. Retry the same slot on interruption,
// with a finite budget even under repeated signals. The handshake
// writer already has CLOEXEC and must survive all setup failures.
pub(super) unsafe fn sweep(bound: i32, error_write: i32) {
    for fd in 3..bound {
        if fd == error_write {
            continue;
        }
        let mut retries = 8;
        loop {
            #[cfg(feature = "test-support")]
            let injected = test_hooks::mark_error(fd);
            #[cfg(not(feature = "test-support"))]
            let injected = None;
            let errno = if let Some(errno) = injected {
                errno
            } else if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == 0 {
                break;
            } else {
                child_errno()
            };
            match errno {
                libc::EBADF => break,
                libc::EINTR if retries > 0 => retries -= 1,
                _ => write_child_error(error_write, STAGE_CLOSE_FDS, errno),
            }
        }
    }
}

#[cfg(feature = "test-support")]
pub mod test_hooks {
    use super::super::{
        execute_process_registered, CustodyReservation, ExecControl, ExecResult, UnixProcessSpec,
    };
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering::SeqCst};

    // Only parent-side callbacks may touch TLS. Take before invoking,
    // so they are one-shot and gone before the fork.
    thread_local! {
        static PIPE: Cell<Option<Box<dyn FnOnce(i32)>>> = const { Cell::new(None) };
        static PREPARED: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    }

    pub fn on_pipe(f: impl FnOnce(i32) + 'static) {
        PIPE.set(Some(Box::new(f)));
    }

    pub(in super::super) fn pipe_created(fd: i32) {
        if let Some(f) = PIPE.take() {
            f(fd);
        }
    }

    pub fn on_prepared(f: impl FnOnce() + 'static) {
        PREPARED.set(Some(Box::new(f)));
    }

    pub(in super::super) fn prepared() {
        if let Some(f) = PREPARED.take() {
            f();
        }
    }

    static FORKS: AtomicUsize = AtomicUsize::new(0);
    static SHORT: AtomicBool = AtomicBool::new(false);
    static CANCEL: AtomicBool = AtomicBool::new(false);
    static EXPIRE: AtomicBool = AtomicBool::new(false);
    static FAIL: AtomicBool = AtomicBool::new(false);
    static INTERRUPT_FD: AtomicI32 = AtomicI32::new(-1);

    pub fn forks() -> usize {
        FORKS.load(SeqCst)
    }

    pub(in super::super) fn forking() {
        FORKS.fetch_add(1, SeqCst);
    }

    pub fn arm_short_query() {
        SHORT.store(true, SeqCst);
    }

    pub fn stop_during_query(cancel: bool, expire: bool) {
        CANCEL.store(cancel, SeqCst);
        EXPIRE.store(expire, SeqCst);
    }

    pub(super) fn query_result(
        bytes: i32,
        control: &ExecControl,
        deadline: Option<super::Instant>,
    ) -> i32 {
        if EXPIRE.load(SeqCst) {
            if let Some(end) = deadline {
                std::thread::sleep(end.saturating_duration_since(super::Instant::now()));
            }
        }
        if CANCEL.load(SeqCst) {
            control.cancel();
        }
        if SHORT.load(SeqCst) {
            bytes - 1
        } else {
            bytes
        }
    }

    pub fn arm_mark_eintr_once(fd: i32) {
        INTERRUPT_FD.store(fd, SeqCst);
    }

    pub fn arm_mark_failure() {
        FAIL.store(true, SeqCst);
    }

    // In the child: lock-free atomics only.
    pub(super) fn mark_error(fd: i32) -> Option<i32> {
        if FAIL.load(SeqCst) {
            Some(libc::EIO)
        } else if INTERRUPT_FD
            .compare_exchange(fd, -1, SeqCst, SeqCst)
            .is_ok()
        {
            Some(libc::EINTR)
        } else {
            None
        }
    }

    pub fn disarm_all() {
        PIPE.set(None);
        PREPARED.set(None);
        SHORT.store(false, SeqCst);
        CANCEL.store(false, SeqCst);
        EXPIRE.store(false, SeqCst);
        FAIL.store(false, SeqCst);
        INTERRUPT_FD.store(-1, SeqCst);
    }

    pub fn registered(
        spec: UnixProcessSpec,
        control: ExecControl,
        reservation: CustodyReservation,
    ) -> ExecResult {
        execute_process_registered(spec, control, |_| {}, reservation).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_table_requires_exact_response_and_identity() {
        let mut info: libc::proc_bsdinfo = unsafe { mem::zeroed() };
        info.pbi_pid = 123;
        info.pbi_nfiles = 256;
        let size = mem::size_of_val(&info) as i32;
        for bytes in [-1, 0, size - 1, size + 1] {
            assert_eq!(checked_bound(123, bytes, &info), None);
        }
        assert_eq!(checked_bound(124, size, &info), None);
        // E2: if fd 200 settled and was copied, its slot is inside
        // the child's table even when both limits have become 64.
        let bound = checked_bound(123, size, &info).unwrap();
        assert!((3..bound).contains(&200));
    }

    #[test]
    fn table_budget_refuses_instead_of_truncating() {
        let mut info: libc::proc_bsdinfo = unsafe { mem::zeroed() };
        info.pbi_pid = 123;
        let size = mem::size_of_val(&info) as i32;
        for slots in [0, 3, MAX_SLOTS as u32 + 1, u32::MAX] {
            info.pbi_nfiles = slots;
            assert_eq!(checked_bound(123, size, &info), None);
        }
        info.pbi_nfiles = MAX_SLOTS as u32;
        assert_eq!(checked_bound(123, size, &info), Some(MAX_SLOTS));
    }
}

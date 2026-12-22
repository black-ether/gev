//! Shared host launch gate (SE2-H3b-M; design: SE2-H3a-R1 §R1.2,
//! selected by Jojo over reliance on CLI sequencing).
//!
//! On macOS, descriptor creation is not atomic: `pipe()` creates
//! descriptors without `FD_CLOEXEC`, and a following `fcntl`
//! closes the window only after the fact. A subprocess spawned by
//! unrelated host code inside that window inherits the
//! not-yet-CLOEXEC descriptors (H3a-M measured 228–240 captures
//! per 300 stranger spawns ungated, 0 of 200 gated). Linux does
//! not need this gate: `pipe2(O_CLOEXEC)` and `F_DUPFD_CLOEXEC`
//! are atomic there.
//!
//! The gate is a single process-wide mutex serialising the
//! *creation-plus-spawn* spans of every participant in the host:
//!
//! - the Unix executor (`exec::unix`): held from before its pipe
//!   creation through the fork and the parent's closing of the
//!   child's pipe ends — its pre-existing span, unchanged;
//! - CLI extension dispatch (`cli/src/extensions.rs`): held
//!   around the `posix_spawn` call only;
//! - CLI document/rrg launch (`cli/src/document.rs`): held around
//!   `Command::spawn` only; the child is waited on and its output
//!   drained after release.
//!
//! Rules every participant must keep:
//!
//! - Never hold the gate across child execution, waiting, output
//!   draining or cleanup — only across descriptor creation and
//!   the spawn itself.
//! - Release is by RAII: the guard drops on every exit path,
//!   including panics.
//! - Poisoning is tolerated (`acquire` recovers the guard from a
//!   poisoned lock): a participant that panics while holding the
//!   gate must not wedge every later launch in the host. The
//!   mutex protects no data — it is a pure serialisation point —
//!   so a poisoned lock carries no inconsistent state.
//! - Do not nest acquisitions: no participant calls another
//!   participant while holding the gate.
//!
//! Deferred participants: daemon startup, the macOS `ps` process
//! check and editor Git launches do not take the gate yet; they
//! must participate before their hosts' enablement checkpoints
//! (recorded in the SE2-H3b-M task record).

use std::sync::{Mutex, MutexGuard};

static LAUNCH_GATE: Mutex<()> = Mutex::new(());

/// Acquire the shared launch gate. The returned guard releases it
/// on drop, on every path. Poisoning by a panicked former holder
/// is recovered, never propagated.
pub fn acquire() -> MutexGuard<'static, ()> {
    LAUNCH_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Distinguish contention from a poisoned but available gate.
#[cfg(all(target_os = "macos", feature = "test-support"))]
#[doc(hidden)]
pub fn contended() -> bool {
    matches!(
        LAUNCH_GATE.try_lock(),
        Err(std::sync::TryLockError::WouldBlock)
    )
}

#[cfg(test)]
mod tests {
    use super::acquire;

    #[test]
    fn acquire_release_and_reacquire() {
        let guard = acquire();
        // While held, a second acquisition cannot proceed.
        assert!(super::LAUNCH_GATE.try_lock().is_err());
        drop(guard);
        // After release the gate is free again.
        let _guard = acquire();
    }

    #[test]
    fn poisoned_gate_still_acquirable() {
        let holder = std::thread::spawn(|| {
            let _guard = acquire();
            panic!("test: panic while holding the launch gate");
        });
        assert!(holder.join().is_err(), "holder thread must have panicked");
        // The lock is now poisoned; acquisition must recover.
        let _guard = acquire();
    }
}

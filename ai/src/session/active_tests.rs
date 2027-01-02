//! The session's single active-time counter: one monotonic window per
//! committed turn over an accumulated duration that outlives turns,
//! interruptions and resumes.

use super::{ActiveClock, Session};
use std::time::Duration;

#[test]
fn active_clock_banks_elapsed_time_while_the_window_is_open() {
    let mut clock = ActiveClock::default();
    assert_eq!(clock.elapsed(), Duration::ZERO);
    clock.start();
    std::thread::sleep(Duration::from_millis(20));
    let running = clock.elapsed();
    assert!(running >= Duration::from_millis(10), "{running:?}");
    clock.stop();
    let banked = clock.elapsed();
    assert!(banked >= running, "{banked:?} < {running:?}");

    // Closed means closed: an idle session accumulates nothing.
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(clock.elapsed(), banked);

    // A later window adds to the same total rather than replacing it.
    clock.start();
    std::thread::sleep(Duration::from_millis(10));
    clock.stop();
    assert!(clock.elapsed() > banked, "{:?} <= {banked:?}", clock.elapsed());
}

#[test]
fn active_clock_start_and_stop_are_idempotent() {
    let mut clock = ActiveClock::default();
    clock.start();
    std::thread::sleep(Duration::from_millis(10));
    let first_window = clock.elapsed();
    // Starting an open window neither restarts nor double-counts it.
    clock.start();
    assert!(clock.elapsed() >= first_window);
    clock.stop();
    let banked = clock.elapsed();
    // A second stop has nothing left to bank.
    std::thread::sleep(Duration::from_millis(10));
    clock.stop();
    assert_eq!(clock.elapsed(), banked);
}

#[test]
fn active_clock_restores_a_duration_and_starts_idle() {
    let mut clock = ActiveClock::default();
    clock.restore(Duration::from_millis(5_400));
    assert_eq!(clock.elapsed(), Duration::from_millis(5_400));
    // The resumed session is idle: the closed-to-resumed gap is not counted.
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(clock.elapsed(), Duration::from_millis(5_400));
    clock.start();
    std::thread::sleep(Duration::from_millis(10));
    clock.stop();
    assert!(clock.elapsed() > Duration::from_millis(5_400));
}

#[test]
fn a_fresh_session_starts_with_no_active_time_and_stays_idle() {
    let mut session = Session::new();
    assert_eq!(session.active_time(), Duration::ZERO);
    assert_eq!(session.active_ms(), 0);
    // A session with nothing committed accumulates nothing while it waits.
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(session.active_time(), Duration::ZERO);
    assert_eq!(session.active_ms(), 0);
}

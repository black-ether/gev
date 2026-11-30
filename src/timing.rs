//! Opt-in phase timing (P4 profiling fallback).
//!
//! `samply` cannot run on this box: it needs
//! `/proc/sys/kernel/perf_event_paranoid` <= 1, the file is 4 and
//! `/proc` is read-only here. `perf` is not installed and apt is
//! unusable. So hotspot profiling is done with manual spans:
//! set `RRG_TIMING=1` and each span prints one line to stderr:
//! `timing <name> <millis>`. When the variable is unset (the
//! default), the only cost is one `OnceLock` check per span —
//! timing is never on in production runs.
//!
//! Spans nest; a span prints when it is dropped, so child spans
//! print before their parent. Aggregate with e.g.:
//! `RRG_TIMING=1 rrg --tier treesitter eval/corpus/flask 2>&1 >/dev/null | sort | uniq -c`

use std::sync::OnceLock;
use std::time::Instant;

/// True when `RRG_TIMING` is set to a non-empty, non-`0` value.
pub fn enabled() -> bool {
    static ONCE: OnceLock<bool> = OnceLock::new();
    *ONCE.get_or_init(|| {
        std::env::var("RRG_TIMING").map(|v| !v.is_empty() && v != "0").unwrap_or(false)
    })
}

/// A named timing span. Prints `timing <name> <ms>` to stderr on
/// drop when timing is enabled; otherwise a no-op.
pub struct Span {
    name: &'static str,
    start: Instant,
}

impl Span {
    pub fn new(name: &'static str) -> Self {
        Span { name, start: Instant::now() }
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if enabled() {
            eprintln!("timing {} {:.3}", self.name, self.start.elapsed().as_secs_f64() * 1000.0);
        }
    }
}

/// Run `f` inside a span, returning its value. When timing is off
/// this is just a call (one `enabled()` check).
pub fn span<T>(name: &'static str, f: impl FnOnce() -> T) -> T {
    if enabled() {
        let _s = Span::new(name);
        f()
    } else {
        f()
    }
}

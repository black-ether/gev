//! Actual allocator-measured collector memory (SE1 corrective, B4/B5
//! evidence). Kept separate from the collector's internally estimated
//! `peak_working_memory_bytes()` figure.

use gev_ai::exec::collector::BoundedCollector;
use gev_ai::exec::OutputLimits;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct CountingAllocator;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc(layout);
        if !ptr.is_null() {
            let cur = CURRENT.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
            PEAK.fetch_max(cur, Ordering::SeqCst);
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc_zeroed(layout);
        if !ptr.is_null() {
            let cur = CURRENT.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
            PEAK.fetch_max(cur, Ordering::SeqCst);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        CURRENT.fetch_sub(layout.size(), Ordering::SeqCst);
        System.dealloc(ptr, layout);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_ptr = System.realloc(ptr, layout, new_size);
        if !new_ptr.is_null() {
            CURRENT.fetch_sub(layout.size(), Ordering::SeqCst);
            let cur = CURRENT.fetch_add(new_size, Ordering::SeqCst) + new_size;
            PEAK.fetch_max(cur, Ordering::SeqCst);
        }
        new_ptr
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn actual_collector_memory_is_bounded_and_reported_separately() {
    let block = vec![b'a'; 64 * 1024];
    let baseline = CURRENT.load(Ordering::SeqCst);
    PEAK.store(baseline, Ordering::SeqCst);
    let mut collector = BoundedCollector::new(OutputLimits::default());
    let mut fed = 0usize;
    while fed < 10 * 1024 * 1024 {
        collector.push(&block);
        fed += block.len();
    }
    let estimated = collector.peak_working_memory_bytes();
    let out = collector.finish();
    let actual_peak = PEAK.load(Ordering::SeqCst).saturating_sub(baseline);
    println!(
        "collector 10 MiB stream: internally estimated peak = {estimated} bytes; actual allocator peak delta = {actual_peak} bytes; raw observed = {}; retained = {}",
        out.raw_bytes_observed, out.retained_bytes
    );
    assert_eq!(out.raw_bytes_observed, fed);
    assert_eq!(out.capture, gev_ai::exec::CaptureStatus::Truncated);
    assert_eq!(out.retained_bytes, 50 * 1024);
    assert_eq!(
        out.sanitised_bytes_produced,
        out.retained_bytes + out.omitted_bytes
    );
    assert!(
        actual_peak < 256 * 1024,
        "actual allocator peak must stay bounded, measured {actual_peak} bytes"
    );
    assert!(
        estimated < 256 * 1024,
        "internal estimate must stay bounded, measured {estimated} bytes"
    );
}

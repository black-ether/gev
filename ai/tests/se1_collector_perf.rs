//! SE1 collector performance measurement (B4). Ignored by default;
//! run with `cargo test --release --test se1_collector_perf -- --ignored --nocapture`.

use gev_ai::exec::collector::BoundedCollector;
use gev_ai::exec::OutputLimits;

fn run(name: &str, chunks: usize, chunk_len: usize, make: impl Fn(usize) -> u8) {
    let data: Vec<u8> = (0..chunks * chunk_len).map(&make).collect();
    let start = std::time::Instant::now();
    let mut c = BoundedCollector::new(OutputLimits::default());
    for piece in data.chunks(chunk_len) {
        c.push(piece);
    }
    let out = c.finish();
    let elapsed = start.elapsed();
    println!(
        "PERF {name}: {} bytes in {} chunks of {}: {:?} (raw observed {}, retained {})",
        data.len(),
        chunks,
        chunk_len,
        elapsed,
        out.raw_bytes_observed,
        out.retained_bytes
    );
}

#[test]
#[ignore = "release-mode performance measurement"]
fn perf_probe() {
    run("ascii10m", 160, 64 * 1024, |i| b'a' + (i % 26) as u8);
    run("ff256k_one", 1, 256 * 1024, |_| 0xff);
    run("ff1m_one", 1, 1024 * 1024, |_| 0xff);
    run("mixed1m_one", 1, 1024 * 1024, |i| {
        if i % 2 == 0 {
            b'a'
        } else {
            0xff
        }
    });
    run("ff256k_1byte", 256 * 1024, 1, |_| 0xff);
    run("mixed256k_1byte", 256 * 1024, 1, |i| {
        if i % 2 == 0 {
            b'a'
        } else {
            0xff
        }
    });
}

//! Independent A8j.3d acceptance extension.
//!
//! Built with a bare `rustc` invocation by
//! `a8j3d_verify.py` — no Cargo project, no gev crates, no
//! shared code with the host. It exists so the extension
//! lifecycle is exercised the way a third-party developer
//! would experience it: a native executable, a manifest, and
//! a declared resource file.
//!
//! Commands (the manifest maps each name to this argv prefix):
//!   probe       report argv/cwd/environment, read the
//!               declared resource, and bump a persistent
//!               counter in GEV_EXTENSION_DATA_DIR
//!   fail        write to stderr and exit 7
//!   echo-stdin  echo stdin back with a byte count

use std::env;
use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::exit;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("probe") => probe(&args[1..]),
        Some("fail") => {
            eprintln!("probe: deliberate failure");
            exit(7);
        }
        Some("echo-stdin") => {
            let mut buf = Vec::new();
            io::stdin().read_to_end(&mut buf).unwrap();
            println!("stdin-bytes: {}", buf.len());
            print!("{}", String::from_utf8_lossy(&buf));
        }
        other => {
            eprintln!("probe: unknown command {other:?}");
            exit(2);
        }
    }
}

fn probe(tail: &[String]) {
    println!("probe-argv: {}", tail.join(" "));
    println!(
        "probe-cwd: {}",
        env::current_dir().unwrap().display()
    );

    // The declared resource resolves relative to the installed
    // executable, per the package layout in the user guide.
    let exe = env::current_exe().unwrap();
    let resource: PathBuf = exe
        .parent()
        .unwrap()
        .join("data")
        .join("greeting.txt");
    let greeting = fs::read_to_string(&resource)
        .unwrap_or_else(|e| format!("<unreadable {}: {e}>", resource.display()));
    println!("probe-resource: {}", greeting.trim());

    // Environment report: the host must supply the data dir;
    // the marker is only visible under --inherit-env.
    let data = env::var("GEV_EXTENSION_DATA_DIR")
        .unwrap_or_else(|_| "<unset>".to_string());
    println!("probe-data-dir: {data}");
    match env::var("A8J3D_MARKER") {
        Ok(v) => println!("probe-marker: {v}"),
        Err(_) => println!("probe-marker: <absent>"),
    }
    println!(
        "probe-home: {}",
        if env::var_os("HOME").is_some() || env::var_os("USERPROFILE").is_some() {
            "present"
        } else {
            "absent"
        }
    );
    let mut keys: Vec<String> = env::vars_os()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    keys.sort();
    println!("probe-env-keys: {}", keys.join(","));

    // Persistent data: one counter file in the data directory,
    // incremented on every probe run. It must survive removal
    // and be picked up again on reinstall.
    if data != "<unset>" {
        let counter = PathBuf::from(&data).join("counter.txt");
        let n: u64 = fs::read_to_string(&counter)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
            + 1;
        fs::write(&counter, format!("{n}\n")).unwrap();
        println!("probe-count: {n}");
    }
}

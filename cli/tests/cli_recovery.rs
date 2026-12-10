#![cfg(any(windows, target_os = "linux", target_os = "macos"))]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn independent_executable_recovers_a_prepared_journal_without_gev() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let home = Temp(
        std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("gev-recovery-test-{}-{nonce}", std::process::id())),
    );
    let root = home.0.join("install");
    let config = home.0.join(".config/gev");
    let registry = config.join("extensions");
    fs::create_dir_all(&registry).unwrap();
    fs::create_dir(&root).unwrap();
    let normal = root.join(format!("gev{}", std::env::consts::EXE_SUFFIX));
    let recovery = root.join(format!("gev-recover{}", std::env::consts::EXE_SUFFIX));
    fs::copy(env!("CARGO_BIN_EXE_gev"), &normal).unwrap();
    fs::copy(&normal, &recovery).unwrap();
    let mut journal = toml::Table::new();
    journal.insert("schema".into(), 1.into());
    journal.insert("registry_change".into(), true.into());
    for (key, value) in [
        ("id", "0123456789abcdef0123456789abcdef"),
        ("phase", "prepared"),
        ("channel", "stable"),
        ("target", env!("GEV_BUILD_TARGET")),
        ("config_root", config.to_str().unwrap()),
        ("before_version", "0.1.0"),
        ("after_version", "0.2.0"),
    ] {
        journal.insert(key.into(), value.into());
    }
    let journal_path = root.join("update-in-progress.toml");
    fs::write(&journal_path, toml::to_string(&journal).unwrap()).unwrap();
    let mut claim = toml::Table::new();
    claim.insert("id".into(), journal["id"].clone());
    claim.insert(
        "install_root".into(),
        root.canonicalize().unwrap().to_str().unwrap().into(),
    );
    let claim_path = registry.join(".gev-managed-update");
    fs::write(&claim_path, toml::to_string(&claim).unwrap()).unwrap();
    let blocked = Command::new(&normal).arg("--version").output().unwrap();
    assert_eq!(blocked.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("gev-recover"));
    let registry_command = || {
        Command::new(env!("CARGO_BIN_EXE_gev"))
            .args(["ext", "list"])
            .env("GEV_CONFIG_DIR", &config)
            .output()
            .unwrap()
    };
    let blocked = registry_command();
    assert_eq!(blocked.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("interrupted managed update"));

    fs::remove_file(normal).unwrap();
    for expected in ["Recovered the interrupted update", "No interrupted update"] {
        let recovered = Command::new(&recovery)
            .arg("--recover")
            .env("HOME", &home.0)
            .output()
            .unwrap();
        assert!(
            recovered.status.success(),
            "{}",
            String::from_utf8_lossy(&recovered.stderr)
        );
        assert!(String::from_utf8_lossy(&recovered.stdout).contains(expected));
        assert!(!journal_path.exists());
        assert!(!claim_path.exists());
    }
    assert!(registry_command().status.success());
}

//! Binary-level tests for generic executable dispatch and the editor bindings.
//!
//! Each test stages its own registry under an isolated home. A native fixture
//! records which executable ran and the argv it received. The blocking provider
//! fixture also checks that a missing or broken editor cannot reach AI dispatch.

use gev_ai::client::{AuthMethod, CredentialEnvelope, Provider};
use gev_ai::gevcard::{PlaintextConsent, SetupOutcome};
use gev_ai::manage::{AddDefinition, SelectionHalf};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

// ---- The fake companion --------------------------

const FAKE_SOURCE: &str = r#"
use std::io::{Read as _, Write as _};

#[cfg(windows)]
fn event_leaked(raw: &str) -> bool {
    type HANDLE = *mut core::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetEvent(handle: HANDLE) -> i32;
    }
    let handle: usize = raw.parse().unwrap();
    unsafe { SetEvent(handle as HANDLE) != 0 }
}

fn main() {
    let mut native = std::env::args_os().skip(1);
    match native.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("extension-read") => {
            let mut body = Vec::new();
            std::io::stdin().read_to_end(&mut body).unwrap();
            for arg in native {
                writeln!(std::io::stdout(), "arg={:?}", arg.as_encoded_bytes()).unwrap();
            }
            writeln!(std::io::stdout(), "stdin={body:?}").unwrap();
            let package = std::env::current_exe().unwrap();
            let resource = package.parent().unwrap().parent().unwrap().join("data/defaults.txt");
            writeln!(std::io::stdout(), "resource={}", std::fs::read_to_string(resource).unwrap()).unwrap();
            eprintln!("cwd={}", std::env::current_dir().unwrap().display());
            eprintln!("secret={:?}", std::env::var_os("GEV_FIXTURE_SECRET"));
            eprintln!("data={}", std::env::var_os("GEV_EXTENSION_DATA_DIR").unwrap().to_string_lossy());
            std::process::exit(if cfg!(windows) { 513 } else { 37 });
        }
        Some("extension-no-read") => {
            if let Some(raw) = native
                .next()
                .as_deref()
                .and_then(|arg| arg.to_str())
                .and_then(|arg| arg.strip_prefix("inherit-event="))
            {
                let leaked = {
                    #[cfg(windows)]
                    {
                        event_leaked(raw)
                    }
                    #[cfg(not(windows))]
                    {
                        let _ = raw;
                        false
                    }
                };
                println!("event_leaked={leaked}");
                std::process::exit(if leaked { 77 } else { 0 });
            }
            writeln!(std::io::stdout(), "ran without reading stdin").unwrap();
            return;
        }
        Some("extension-hold") => {
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "ready").unwrap();
            stdout.flush().unwrap();
            let mut input = [0];
            std::io::stdin().read_exact(&mut input).unwrap();
            assert_eq!(input, [b'x']);
            std::process::exit(42);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Some("extension-signal") => {
            unsafe extern "C" { fn raise(sig: i32) -> i32; }
            unsafe { raise(15); }
            unreachable!();
        }
        _ => {}
    }
    let mut out = String::new();
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    out.push_str(&format!("exe={exe}\n"));
    out.push_str(&format!("argc={}\n", args.len()));
    for arg in &args {
        out.push_str(arg);
        out.push('\n');
    }
    if let Ok(record) = std::env::var("FAKE_EDITOR_RECORD") {
        let _ = std::fs::write(&record, &out);
    }
    let _ = std::io::stdout().flush();
    let code: i32 = std::env::var("FAKE_EDITOR_EXIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    std::process::exit(code);
}
"#;

fn exe_name(stem: &str) -> String {
    format!("{stem}{}", std::env::consts::EXE_SUFFIX)
}

/// Spawn a copied `gev` binary, retrying only transient Linux ETXTBSY.
fn spawn_gev(command: &mut Command) -> std::io::Result<std::process::Child> {
    let mut retries = 0;
    loop {
        match command.spawn() {
            Ok(child) => return Ok(child),
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy && retries < 10 =>
            {
                retries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error),
        }
    }
}

fn output_gev(command: &mut Command) -> std::io::Result<Output> {
    use std::process::Stdio;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn_gev(command)?.wait_with_output()
}

/// The fake companion binary, compiled under the owned
/// fixture root and kept only while a layout needs to copy it.
struct MasterFixture {
    path: PathBuf,
    _dir: gev_ai::temp::TestDir,
}

impl std::ops::Deref for MasterFixture {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

fn fake_editor_master() -> Arc<MasterFixture> {
    static MASTER: OnceLock<Mutex<std::sync::Weak<MasterFixture>>> = OnceLock::new();
    let slot = MASTER.get_or_init(|| Mutex::new(std::sync::Weak::new()));
    let mut slot = slot.lock().unwrap();
    if let Some(existing) = slot.upgrade() {
        return existing;
    }
    let guard = gev_ai::temp::TestDir::new("gev-a8c-fake");
    let dir = guard.path().to_path_buf();
    let source = dir.join("fake_editor.rs");
    std::fs::write(&source, FAKE_SOURCE).unwrap();
    let out = dir.join(exe_name("fake-editor"));
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let status = Command::new(rustc)
        .args(["--edition", "2021", "-O"])
        .arg(&source)
        .arg("-o")
        .arg(&out)
        .status()
        .expect("rustc runs to build the fake companion");
    assert!(status.success(), "the fake companion compiles");
    let master = Arc::new(MasterFixture {
        path: out,
        _dir: guard,
    });
    *slot = Arc::downgrade(&master);
    master
}

// ---- The layout ----------------------------------

struct Layout {
    root: PathBuf,
    _guard: gev_ai::temp::TestDir,
    bin: PathBuf,
    path_dir: PathBuf,
    empty_dir: PathBuf,
}

impl Layout {
    /// A scratch layout holding a copy of the
    /// real `gev` binary. Nothing else is planted:
    /// each test decides where the companion is.
    fn new(tag: &str) -> Layout {
        let guard = gev_ai::temp::TestDir::new(&format!("gev-a8c-{tag}"));
        // Preserve the canonical path shape the registry's link checks expect.
        let root = guard
            .path()
            .canonicalize()
            .unwrap_or_else(|_| guard.path().to_path_buf());
        let bin = root.join("bin");
        let path_dir = root.join("on-path");
        let empty_dir = root.join("empty");
        for dir in [&bin, &path_dir, &empty_dir] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::copy(env!("CARGO_BIN_EXE_gev"), bin.join(exe_name("gev")))
            .expect("the gev binary copies into the layout");
        Layout {
            root,
            _guard: guard,
            bin,
            path_dir,
            empty_dir,
        }
    }

    fn gev(&self) -> PathBuf {
        self.bin.join(exe_name("gev"))
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn stage_editor(&self, inherit: bool) -> PathBuf {
        let installation = self.home().join(".config/gev/extensions/gev-editor");
        let package = installation.join("package");
        std::fs::create_dir_all(&package).unwrap();
        let manifest = include_str!("../../tui/extension.toml");
        std::fs::write(package.join("extension.toml"), manifest).unwrap();
        let table = manifest.parse::<toml::Table>().unwrap();
        let binary = package.join(
            table["executables"][env!("GEV_BUILD_TARGET")]
                .as_str()
                .unwrap(),
        );
        std::fs::copy(&**fake_editor_master(), &binary).unwrap();
        if inherit {
            std::fs::write(installation.join(".inherit-environment"), "inherit\n").unwrap();
        }
        binary
    }

    /// Place a decoy beside the gev copy.
    fn plant_sibling(&self) -> PathBuf {
        let target = self.bin.join(exe_name("gev-editor"));
        std::fs::copy(&**fake_editor_master(), &target).unwrap();
        target
    }

    /// Place a decoy on PATH.
    fn plant_on_path(&self) -> PathBuf {
        let target = self.path_dir.join(exe_name("gev-editor"));
        std::fs::copy(&**fake_editor_master(), &target).unwrap();
        target
    }

    fn record_path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// Run the layout's gev copy with an explicit
    /// PATH (the layout's PATH directory, or the
    /// empty directory to scrub the fallback away)
    /// and extra environment for the child.
    fn run(&self, args: &[&str], path: &Path, extra_env: &[(&str, &str)]) -> Output {
        let workdir = self.root.join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let mut cmd = Command::new(self.gev());
        cmd.args(args)
            .current_dir(&workdir)
            .env("PATH", path)
            .env("HOME", self.home())
            .env("USERPROFILE", self.home())
            .env_remove("FAKE_EDITOR_RECORD")
            .env_remove("FAKE_EDITOR_EXIT");
        for var in [
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ] {
            cmd.env_remove(var);
        }
        for (name, value) in extra_env {
            cmd.env(name, value);
        }
        output_gev(&mut cmd).expect("the gev copy runs")
    }

    /// `run`, with piped stdin (the A8f shapes):
    /// the bytes are written to the child's stdin,
    /// which is then closed before the wait.
    fn run_stdin(
        &self,
        args: &[&str],
        path: &Path,
        extra_env: &[(&str, &str)],
        stdin_bytes: &[u8],
    ) -> Output {
        use std::process::Stdio;
        let workdir = self.root.join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let mut cmd = Command::new(self.gev());
        cmd.args(args)
            .current_dir(&workdir)
            .env("PATH", path)
            .env("HOME", self.home())
            .env("USERPROFILE", self.home())
            .env_remove("FAKE_EDITOR_RECORD")
            .env_remove("FAKE_EDITOR_EXIT");
        for var in [
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ] {
            cmd.env_remove(var);
        }
        for (name, value) in extra_env {
            cmd.env(name, value);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = spawn_gev(&mut cmd).expect("the gev copy spawns");
        child
            .stdin
            .as_mut()
            .expect("the child's stdin is piped")
            .write_all(stdin_bytes)
            .expect("the stdin bytes are written");
        child.wait_with_output().expect("the gev copy runs")
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A companion record: which executable ran, and
/// the argv lines it received, in order.
struct Record {
    exe: String,
    args: Vec<String>,
}

fn read_record(path: &Path) -> Record {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("the companion record exists at {}: {e}", path.display()));
    let mut lines = text.lines();
    let exe = lines
        .next()
        .and_then(|l| l.strip_prefix("exe="))
        .expect("the record names its executable")
        .to_string();
    let argc: usize = lines
        .next()
        .and_then(|l| l.strip_prefix("argc="))
        .and_then(|n| n.parse().ok())
        .expect("the record counts its arguments");
    let args: Vec<String> = lines.map(|l| l.to_string()).collect();
    assert_eq!(args.len(), argc, "the record's lines match its count");
    Record { exe, args }
}

fn canonical(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

// ---- A8j.1: independently compiled executable in a pre-staged registry ----

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod extension_tests {
    use super::*;

    #[cfg(windows)]
    struct InheritableEvent(usize);

    #[cfg(windows)]
    impl InheritableEvent {
        fn new() -> Self {
            type HANDLE = *mut core::ffi::c_void;
            #[link(name = "kernel32")]
            extern "system" {
                fn CreateEventW(
                    attrs: *const core::ffi::c_void,
                    manual: i32,
                    initial: i32,
                    name: *const u16,
                ) -> HANDLE;
                fn DuplicateHandle(
                    source_process: HANDLE,
                    source_handle: HANDLE,
                    target_process: HANDLE,
                    target_handle: *mut HANDLE,
                    desired_access: u32,
                    inherit: i32,
                    options: u32,
                ) -> i32;
                fn GetCurrentProcess() -> HANDLE;
                fn CloseHandle(handle: HANDLE) -> i32;
            }
            let raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            assert!(!raw.is_null(), "CreateEventW failed");
            let process = unsafe { GetCurrentProcess() };
            let mut inherited = std::ptr::null_mut();
            assert_ne!(
                unsafe { DuplicateHandle(process, raw, process, &mut inherited, 0, 1, 0x2) },
                0,
                "DuplicateHandle failed"
            );
            unsafe { CloseHandle(raw) };
            Self(inherited as usize)
        }

        fn raw(&self) -> usize {
            self.0
        }
    }

    #[cfg(windows)]
    impl Drop for InheritableEvent {
        fn drop(&mut self) {
            type HANDLE = *mut core::ffi::c_void;
            #[link(name = "kernel32")]
            extern "system" {
                fn CloseHandle(handle: HANDLE) -> i32;
            }
            unsafe { CloseHandle(self.0 as HANDLE) };
        }
    }

    fn extension_command(layout: &Layout) -> Command {
        let mut command = Command::new(layout.gev());
        command
            .current_dir(&layout.root)
            .env("HOME", &layout.root)
            .env("GEV_FIXTURE_SECRET", "ambient-value")
            .env(
                "GEV_EXTENSION_DATA_DIR",
                "caller-cannot-replace-managed-path",
            );
        command
    }

    fn extension_manifest(id: &str) -> String {
        format!(
            "contract = 1\nid = '{id}'\nversion = '1.0'\nresources = ['data/defaults.txt']\n\
             [executables]\n'{}' = 'bin/{}'\n\
             [commands]\nread = ['extension-read']\nprobe = ['extension-no-read']\n\
             hold = ['extension-hold']\n\
             stop = ['extension-signal']\n",
            env!("GEV_BUILD_TARGET"),
            exe_name("fixture"),
        )
    }

    fn stage_extension(layout: &Layout, id: &str) -> PathBuf {
        let package = layout.root.join(format!(".config/gev/extensions/{id}/package"));
        write_extension_package(&package, id);
        package
    }

    fn write_extension_package(package: &Path, id: &str) {
        std::fs::create_dir_all(package.join("bin")).unwrap();
        std::fs::create_dir_all(package.join("data")).unwrap();
        std::fs::copy(
            &**fake_editor_master(),
            package.join("bin").join(exe_name("fixture")),
        )
        .unwrap();
        std::fs::write(package.join("data/defaults.txt"), "fixture-data").unwrap();
        std::fs::write(package.join("extension.toml"), extension_manifest(id)).unwrap();
    }

    fn install(layout: &Layout, source: &Path, inherit: bool) -> Command {
        let mut command = extension_command(layout);
        command.args(["ext", "install"]).arg(source);
        if inherit {
            command.arg("--inherit-env");
        }
        command
    }

    fn assert_registry_entries(layout: &Layout, expected: &[&str]) {
        let registry = layout.root.join(".config/gev/extensions");
        let mut entries: Vec<_> = std::fs::read_dir(registry)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        entries.sort();
        assert_eq!(entries, expected);
    }

    #[test]
    fn extension_install_copies_declared_files_and_requires_an_explicit_grant() {
        let layout = Layout::new("extension-install");
        let relative = Path::new("source with spaces");
        let source = layout.root.join(relative);
        write_extension_package(&source, "example");
        std::fs::write(source.join(".inherit-environment"), "inherit\n").unwrap();
        std::fs::write(source.join("undeclared.txt"), "do not copy").unwrap();
        let record = layout.record_path("must-not-run-during-install.txt");
        let result = output_gev(
            install(&layout, relative, false).env("FAKE_EDITOR_RECORD", &record),
        )
        .unwrap();
        assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
        assert!(result.stdout.is_empty());
        assert!(!record.exists());
        assert_registry_entries(&layout, &[".registry.lock", "example"]);
        let installed = layout.root.join(".config/gev/extensions/example");
        assert!(!installed.join(".inherit-environment").exists());
        assert!(!installed.join("package/.inherit-environment").exists());
        assert!(!installed.join("package/undeclared.txt").exists());
        assert!(!layout.root.join(".config/gev/extension-data").exists());
        assert_eq!(
            std::fs::read(installed.join("package/data/defaults.txt")).unwrap(),
            b"fixture-data"
        );

        std::fs::write(source.join("data/defaults.txt"), "changed").unwrap();
        let result = output_gev(&mut install(&layout, relative, true)).unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(stderr(&result).contains("already installed"));
        assert!(!installed.join(".inherit-environment").exists());
        assert_eq!(
            std::fs::read(installed.join("package/data/defaults.txt")).unwrap(),
            b"fixture-data"
        );
        let restricted = output_gev(
            extension_command(&layout).args(["ext", "run", "example", "read"]),
        )
        .unwrap();
        assert_eq!(
            restricted.status.code(),
            Some(if cfg!(windows) { 513 } else { 37 }),
            "{}",
            stderr(&restricted)
        );
        assert!(stderr(&restricted).contains("secret=None"));

        std::fs::write(
            source.join("extension.toml"),
            extension_manifest("approved"),
        )
        .unwrap();
        let result = output_gev(&mut install(&layout, relative, true)).unwrap();
        assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
        let approved = layout.root.join(".config/gev/extensions/approved");
        assert_eq!(
            std::fs::read(approved.join(".inherit-environment")).unwrap(),
            b"inherit\n"
        );
        assert!(!approved.join("package/.inherit-environment").exists());
        let inherited = output_gev(
            extension_command(&layout).args(["ext", "run", "approved", "read"]),
        )
        .unwrap();
        assert_eq!(
            inherited.status.code(),
            Some(if cfg!(windows) { 513 } else { 37 }),
            "{}",
            stderr(&inherited)
        );
        assert!(stderr(&inherited).contains("secret=Some(\"ambient-value\")"));
    }

    #[test]
    fn extension_install_rejects_bad_paths_files_and_targets_without_registering() {
        let layout = Layout::new("extension-install-invalid");
        let source = layout.root.join("source");
        write_extension_package(&source, "example");
        let path = source.join("extension.toml");
        let manifest = extension_manifest("example");
        for (bad, diagnostic) in [
            (
                manifest.replace("contract = 1", "contract = 7"),
                "unsupported contract",
            ),
            (
                manifest.replace("'example'", "'nul'"),
                "invalid manifest ID",
            ),
            (
                manifest.replace("data/defaults.txt", "../outside"),
                "invalid package path",
            ),
            (
                manifest.replace(env!("GEV_BUILD_TARGET"), "other-target"),
                "does not support target",
            ),
        ] {
            std::fs::write(&path, bad).unwrap();
            let result = output_gev(&mut install(&layout, &source, false)).unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert!(stderr(&result).contains(diagnostic), "{}", stderr(&result));
            assert!(!layout.root.join(".config/gev/extensions").exists());
        }
        std::fs::write(&path, &manifest).unwrap();
        let resource = source.join("data/defaults.txt");
        std::fs::remove_file(&resource).unwrap();
        let result = output_gev(&mut install(&layout, &source, false)).unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(stderr(&result).contains("data/defaults.txt"));
        assert_registry_entries(&layout, &[".registry.lock"]);

        let outside = layout.root.join("outside.txt");
        std::fs::write(&outside, "outside package").unwrap();
        std::fs::hard_link(&outside, &resource).unwrap();
        let result = output_gev(&mut install(&layout, &source, false)).unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(stderr(&result).contains("hard-linked file"));
        assert_registry_entries(&layout, &[".registry.lock"]);
        assert_eq!(std::fs::read(&outside).unwrap(), b"outside package");

        std::fs::remove_file(&resource).unwrap();
        std::fs::write(&resource, "fixture-data").unwrap();
        let multi_target =
            manifest.replace("[commands]", "foreign-target = 'bin/foreign'\n\n[commands]");
        std::fs::write(&path, multi_target).unwrap();
        let result = output_gev(&mut install(&layout, &source, false)).unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(stderr(&result).contains("bin/foreign"));
        assert_registry_entries(&layout, &[".registry.lock"]);
        std::fs::write(&path, manifest).unwrap();
        let executable = source.join("bin").join(exe_name("fixture"));
        std::fs::write(&executable, "not a native executable").unwrap();
        let result = output_gev(&mut install(&layout, &source, false)).unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(stderr(&result).contains("executable is invalid"));
        assert_registry_entries(&layout, &[".registry.lock"]);
    }

    #[test]
    fn extension_install_serializes_competing_publishers() {
        use std::process::Stdio;
        let layout = Layout::new("extension-install-race");
        let source = layout.root.join("source");
        write_extension_package(&source, "example");
        let start = |inherit| {
            spawn_gev(
                install(&layout, &source, inherit)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped()),
            )
            .unwrap()
        };
        let restricted = start(false);
        let approved = start(true);
        let restricted = restricted.wait_with_output().unwrap();
        let approved = approved.wait_with_output().unwrap();
        assert_ne!(restricted.status.success(), approved.status.success());
        let loser = if restricted.status.success() {
            &approved
        } else {
            &restricted
        };
        assert!(
            stderr(loser).contains("already installed"),
            "{}",
            stderr(loser)
        );
        assert_registry_entries(&layout, &[".registry.lock", "example"]);
        let registered = layout.root.join(".config/gev/extensions/example");
        assert_eq!(
            registered.join(".inherit-environment").is_file(),
            approved.status.success()
        );
        assert_eq!(
            std::fs::read(registered.join("package/data/defaults.txt")).unwrap(),
            b"fixture-data"
        );
    }

    #[test]
    fn extension_install_refuses_a_held_registry_lock() {
        let layout = Layout::new("extension-install-lock");
        let source = layout.root.join("source");
        write_extension_package(&source, "example");
        let registry = layout.root.join(".config/gev/extensions");
        std::fs::create_dir_all(&registry).unwrap();
        let sidecar = registry.join(".registry.lock");
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&sidecar)
            .unwrap();
        lock.lock().unwrap();
        let blocked = output_gev(&mut install(&layout, &source, false)).unwrap();
        assert_eq!(blocked.status.code(), Some(1));
        assert!(
            stderr(&blocked).contains("another gev process"),
            "{}",
            stderr(&blocked)
        );
        assert_registry_entries(&layout, &[".registry.lock"]);
        drop(lock);
        let result = output_gev(&mut install(&layout, &source, false)).unwrap();
        assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
        assert_registry_entries(&layout, &[".registry.lock", "example"]);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn extension_install_refuses_linked_directories_and_uses_private_permissions() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let layout = Layout::new("extension-install-links");
        let source = layout.root.join("source");
        write_extension_package(&source, "example");
        let data = source.join("data");
        let outside = layout.root.join("outside");
        std::fs::rename(&data, &outside).unwrap();
        symlink(&outside, &data).unwrap();
        let result = output_gev(&mut install(&layout, &source, false)).unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(stderr(&result).contains("data/defaults.txt"));
        assert_registry_entries(&layout, &[".registry.lock"]);
        std::fs::remove_file(&data).unwrap();
        std::fs::rename(&outside, &data).unwrap();

        let registry = layout.root.join(".config/gev/extensions");
        std::fs::remove_file(registry.join(".registry.lock")).unwrap();
        let outside_lock = layout.root.join("outside.lock");
        std::fs::write(&outside_lock, "unchanged").unwrap();
        symlink(&outside_lock, registry.join(".registry.lock")).unwrap();
        let result = output_gev(&mut install(&layout, &source, false)).unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(stderr(&result).contains("extension registry lock"));
        assert_eq!(std::fs::read(&outside_lock).unwrap(), b"unchanged");
        std::fs::remove_file(registry.join(".registry.lock")).unwrap();
        let result = output_gev(&mut install(&layout, &source, false)).unwrap();
        assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
        assert_eq!(
            std::fs::metadata(registry.join("example"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert!(
            std::fs::metadata(registry.join("example/package/bin/fixture"))
                .unwrap()
                .permissions()
                .mode()
                & 0o100
                != 0
        );
    }

    fn list(layout: &Layout) -> Output {
        output_gev(extension_command(layout).args(["ext", "list"])).unwrap()
    }

    #[test]
    fn extension_list_is_empty_for_an_absent_or_empty_registry() {
        let layout = Layout::new("extension-list-empty");
        // No registry at all: an empty list, not an error, and
        // listing must not create the registry as a side effect.
        let result = list(&layout);
        assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
        assert!(result.stdout.is_empty(), "{}", stdout(&result));
        assert!(result.stderr.is_empty(), "{}", stderr(&result));
        assert!(!layout.root.join(".config/gev/extensions").exists());

        std::fs::create_dir_all(layout.root.join(".config/gev/extensions")).unwrap();
        let result = list(&layout);
        assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
        assert!(result.stdout.is_empty(), "{}", stdout(&result));
    }

    #[test]
    fn extension_list_reports_healthy_and_broken_in_id_order() {
        let layout = Layout::new("extension-list");
        // Healthy, in full: version, contract, commands, launchable.
        stage_extension(&layout, "example");
        // Valid manifest, damaged payload: not launchable, with the
        // same resource diagnostic dispatch would report.
        let alpha = stage_extension(&layout, "alpha");
        std::fs::remove_file(alpha.join("data/defaults.txt")).unwrap();
        // Damaged manifest: listed with its diagnostic, still exit 0.
        let broken = stage_extension(&layout, "broken");
        std::fs::write(broken.join("extension.toml"), "malformed TOML").unwrap();
        // A regular file where a registration directory belongs.
        std::fs::write(
            layout.root.join(".config/gev/extensions/stray"),
            "not a directory",
        )
        .unwrap();
        // Foreign entries are not registrations: the lock sidecar,
        // staging directories and invalid-ID names never appear.
        let registry = layout.root.join(".config/gev/extensions");
        std::fs::write(registry.join(".registry.lock"), "").unwrap();
        std::fs::create_dir_all(registry.join(".install-1-2")).unwrap();
        std::fs::create_dir_all(registry.join(".remove-1-2")).unwrap();
        std::fs::create_dir_all(registry.join("NotAnId")).unwrap();

        let result = list(&layout);
        assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
        assert!(result.stderr.is_empty(), "{}", stderr(&result));
        let out = stdout(&result);
        let lines: Vec<_> = out.lines().collect();
        assert_eq!(lines.len(), 4, "{out}");
        assert!(
            lines[0].starts_with("alpha  version 1.0  contract 1  commands: "),
            "{out}"
        );
        assert!(lines[0].contains("launchable: no"), "{out}");
        assert!(lines[0].contains("resource 'data/defaults.txt' is unavailable"), "{out}");
        assert!(lines[1].starts_with("broken  launchable: no ("), "{out}");
        assert!(lines[1].contains("manifest"), "{out}");
        assert_eq!(
            lines[2],
            "example  version 1.0  contract 1  commands: hold, probe, read, stop  launchable: yes",
            "{out}"
        );
        assert!(lines[3].starts_with("stray  launchable: no ("), "{out}");
        // Listing is a pure report: no data directory, no child ran.
        assert!(!layout.root.join(".config/gev/extension-data").exists());
    }

    #[test]
    fn extension_list_fails_only_when_the_registry_cannot_be_enumerated() {
        let layout = Layout::new("extension-list-unreadable");
        let gev_dir = layout.root.join(".config/gev");
        std::fs::create_dir_all(&gev_dir).unwrap();
        // `extensions` as a regular file cannot be enumerated.
        std::fs::write(gev_dir.join("extensions"), "not a directory").unwrap();
        let result = list(&layout);
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty(), "{}", stdout(&result));
        assert!(
            stderr(&result).contains("cannot enumerate extension registry"),
            "{}",
            stderr(&result)
        );
    }

    #[test]
    fn extension_list_refuses_a_held_registry_lock() {
        let layout = Layout::new("extension-list-lock");
        stage_extension(&layout, "example");
        let sidecar = layout.root.join(".config/gev/extensions/.registry.lock");
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&sidecar)
            .unwrap();
        lock.lock().unwrap();
        let result = list(&layout);
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty(), "{}", stdout(&result));
        assert!(
            stderr(&result).contains("extension registry lock"),
            "{}",
            stderr(&result)
        );
        drop(lock);
        let result = list(&layout);
        assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
        assert!(stdout(&result).contains("example"), "{}", stdout(&result));
    }

    #[test]
    fn extension_help_lists_the_full_lifecycle_and_malformed_forms_fail() {
        let layout = Layout::new("extension-help");
        for args in [&["ext", "--help"][..], &["ext", "-h"][..]] {
            let result = output_gev(extension_command(&layout).args(args)).unwrap();
            assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
            let out = stdout(&result);
            for form in [
                "gev ext list",
                "gev ext install <directory> [--inherit-env]",
                "gev ext run <id> <command>",
                "gev ext remove <id>",
            ] {
                assert!(out.contains(form), "{form}: {out}");
            }
            assert!(result.stderr.is_empty(), "{}", stderr(&result));
        }
        for args in [
            &["ext"][..],
            &["ext", "list", "extra"][..],
            &["ext", "bogus"][..],
        ] {
            let result = output_gev(extension_command(&layout).args(args)).unwrap();
            assert_eq!(result.status.code(), Some(2), "{args:?}");
            assert!(result.stdout.is_empty(), "{}", stdout(&result));
            assert!(
                stderr(&result).contains("gev ext list"),
                "{}",
                stderr(&result)
            );
        }
    }

    fn write_alias(layout: &Layout, name: &str, body: &str) {
        let directory = layout.root.join(".config/gev/extension-aliases");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join(format!("{name}.toml")), body).unwrap();
    }

    fn remove(layout: &Layout, id: &str) -> Command {
        let mut command = extension_command(layout);
        command.args(["ext", "remove", id]);
        command
    }

    #[test]
    fn extension_remove_clears_a_damaged_registration_and_preserves_user_files() {
        let layout = Layout::new("extension-remove-damaged");
        let package = stage_extension(&layout, "example");
        let installation = package.parent().unwrap();
        std::fs::write(package.join("extension.toml"), "malformed TOML").unwrap();
        std::fs::write(installation.join(".inherit-environment"), "inherit\n").unwrap();
        let cfg = layout.root.join(".config/gev");
        let data = cfg.join("extension-data/example");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("keep"), "extension data").unwrap();
        std::fs::write(cfg.join("ai.toml"), "# user config\n").unwrap();
        let alias = "id = 'example'\ncommand = 'probe'\n";
        write_alias(&layout, "kept", alias);
        stage_extension(&layout, "other");
        let source = layout.root.join("source");
        write_extension_package(&source, "example");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&source, package.join("points-outside")).unwrap();

        for id in ["nul", "../outside", "EXAMPLE"] {
            assert_eq!(
                output_gev(&mut remove(&layout, id)).unwrap().status.code(),
                Some(2)
            );
        }
        let result = output_gev(&mut remove(&layout, "example")).unwrap();
        assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
        assert_registry_entries(&layout, &[".registry.lock", "other"]);
        assert_eq!(
            std::fs::read_to_string(data.join("keep")).unwrap(),
            "extension data"
        );
        assert_eq!(
            std::fs::read_to_string(cfg.join("ai.toml")).unwrap(),
            "# user config\n"
        );
        assert_eq!(
            std::fs::read_to_string(cfg.join("extension-aliases/kept.toml")).unwrap(),
            alias
        );
        assert_eq!(
            std::fs::read_to_string(source.join("data/defaults.txt")).unwrap(),
            "fixture-data"
        );

        let stale = output_gev(extension_command(&layout).arg("kept")).unwrap();
        assert_eq!(stale.status.code(), Some(1));
        assert!(stderr(&stale).contains("extension 'example' is not installed"));
        let missing = output_gev(&mut remove(&layout, "example")).unwrap();
        assert_eq!(missing.status.code(), Some(1));
        assert!(stderr(&missing).contains("could not be unregistered"));
    }

    #[test]
    fn extension_launch_and_remove_lock_before_inspecting_a_registration() {
        let layout = Layout::new("extension-operation-lock");
        let package = stage_extension(&layout, "example");
        std::fs::write(package.join("extension.toml"), "malformed TOML").unwrap();
        let sidecar = layout.root.join(".config/gev/extensions/.registry.lock");
        let guard = std::fs::File::create(sidecar).unwrap();
        guard.lock().unwrap();

        let run = output_gev(
            extension_command(&layout).args(["ext", "run", "example", "probe"]),
        )
        .unwrap();
        assert_eq!(run.status.code(), Some(1));
        assert!(
            stderr(&run).contains("extension registry lock"),
            "{}",
            stderr(&run)
        );
        assert!(stderr(&run).contains("another gev process"));
        let blocked_remove = output_gev(&mut remove(&layout, "example")).unwrap();
        assert_eq!(blocked_remove.status.code(), Some(1));
        assert!(stderr(&blocked_remove).contains("extension registry lock"));
        assert_registry_entries(&layout, &[".registry.lock", "example"]);
    }

    #[test]
    fn extension_remove_serializes_competing_unregistrations() {
        use std::process::Stdio;
        let layout = Layout::new("extension-remove-race");
        stage_extension(&layout, "example");
        let start = || {
            spawn_gev(remove(&layout, "example").stderr(Stdio::piped())).unwrap()
        };
        let first = start();
        let second = start();
        let first = first.wait_with_output().unwrap();
        let second = second.wait_with_output().unwrap();
        assert_ne!(first.status.success(), second.status.success());
        let loser = if first.status.success() {
            &second
        } else {
            &first
        };
        assert!(
            stderr(loser).contains("is not installed"),
            "{}",
            stderr(loser)
        );
        assert_registry_entries(&layout, &[".registry.lock"]);
    }

    #[test]
    fn extension_launch_releases_the_registry_lock_while_the_child_is_running() {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        let layout = Layout::new("extension-wait-unlocked");
        let package = stage_extension(&layout, "example");
        let installation = package.parent().unwrap();
        #[cfg(windows)]
        let deny_delete = {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, FILE_SHARE_WRITE,
            };
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(installation)
                .unwrap()
        };
        let mut launch = spawn_gev(
            extension_command(&layout)
                .args(["ext", "run", "example", "hold"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .unwrap();
        let stdout = launch.stdout.take().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let ready = BufReader::new(stdout).read_line(&mut line).map(|_| line);
            let _ = send.send(ready);
        });
        let ready = receive.recv_timeout(Duration::from_secs(10));
        if !matches!(&ready, Ok(Ok(line)) if line.trim() == "ready") {
            drop(launch.stdin.take());
            let _ = launch.kill();
            let output = launch.wait_with_output().unwrap();
            panic!(
                "child did not reach stdin barrier: {ready:?}, {}",
                stderr(&output)
            );
        }

        let sidecar = layout.root.join(".config/gev/extensions/.registry.lock");
        let probe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(sidecar)
            .unwrap();
        let probe_result = probe.try_lock();
        drop(probe);
        let during_child = output_gev(&mut remove(&layout, "example")).unwrap();
        let remained_registered = installation.is_dir();
        launch.stdin.take().unwrap().write_all(b"x").unwrap();
        let child_result = launch.wait_with_output().unwrap();
        assert_eq!(
            child_result.status.code(),
            Some(42),
            "{}",
            stderr(&child_result)
        );
        assert!(
            probe_result.is_ok(),
            "the registry was still locked during child wait"
        );
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            assert_eq!(
                during_child.status.code(),
                Some(0),
                "{}",
                stderr(&during_child)
            );
            assert!(!remained_registered);
        }
        #[cfg(windows)]
        {
            assert_eq!(during_child.status.code(), Some(1));
            assert!(
                stderr(&during_child).contains("could not be unregistered"),
                "{}",
                stderr(&during_child)
            );
            assert!(remained_registered);
            drop(deny_delete);
            let retry = output_gev(&mut remove(&layout, "example")).unwrap();
            assert_eq!(retry.status.code(), Some(0), "{}", stderr(&retry));
        }
        assert_registry_entries(&layout, &[".registry.lock"]);
    }

    fn output_with_open_input(command: &mut Command) -> Output {
        use std::process::Stdio;
        let mut child = spawn_gev(
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .unwrap();
        let input = child.stdin.take().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("gev did not exit with a live input pipe");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(input);
        child.wait_with_output().unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn extension_dispatch_ignores_decoys_preserves_managed_env_and_does_not_inherit_handles() {
        let layout = Layout::new("extension-decoys-handles");
        let package = stage_extension(&layout, "example");
        for decoy in [
            layout.root.join(exe_name("fixture")),
            layout.path_dir.join(exe_name("fixture")),
            layout.path_dir.join("fixture"),
        ] {
            std::fs::copy(&**fake_editor_master(), decoy).unwrap();
        }
        let event = InheritableEvent::new();
        let handle = format!("inherit-event={}", event.raw());
        let control = Command::new(&**fake_editor_master())
            .args(["extension-no-read", &handle])
            .output()
            .unwrap();
        assert_eq!(control.status.code(), Some(77), "{}", stdout(&control));
        assert!(stdout(&control).contains("event_leaked=true"));

        let result = output_gev(
            extension_command(&layout)
                .env("PATH", &layout.path_dir)
                .env("PATHEXT", ".EXE")
                .env_remove("GEV_EXTENSION_DATA_DIR")
                .env("gev_extension_data_dir", "caller-cannot-replace-managed-path")
                .args(["ext", "run", "example", "probe", &handle]),
        )
        .unwrap();
        assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
        assert!(
            stdout(&result).contains("event_leaked=false"),
            "{}",
            stdout(&result)
        );

        std::fs::write(
            package.parent().unwrap().join(".inherit-environment"),
            "inherit\n",
        )
        .unwrap();
        let inherited = output_gev(
            extension_command(&layout)
                .env("PATH", &layout.path_dir)
                .env_remove("GEV_EXTENSION_DATA_DIR")
                .env("gev_extension_data_dir", "caller-cannot-replace-managed-path")
                .args(["ext", "run", "example", "read", "a b"]),
        )
        .unwrap();
        assert_eq!(
            inherited.status.code(),
            Some(513),
            "{}",
            stderr(&inherited)
        );
        let err = stderr(&inherited);
        assert!(err.contains("secret=Some(\"ambient-value\")"), "{err}");
        let data = err
            .lines()
            .find_map(|line| line.strip_prefix("data="))
            .unwrap();
        assert_eq!(
            canonical(Path::new(data)),
            canonical(&layout.root.join(".config/gev/extension-data/example"))
        );
    }

    #[test]
    fn extension_preserves_arguments_stdio_cwd_data_and_status() {
        use std::ffi::OsString;
        use std::process::Stdio;
        let layout = Layout::new("extension-launch");
        let package = stage_extension(&layout, "example");
        // A package-supplied marker cannot authorize the parent environment.
        std::fs::write(package.join(".inherit-environment"), "inherit\n").unwrap();
        let unusual = {
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStringExt;
                OsString::from_vec(vec![0xff, b'x'])
            }
            #[cfg(windows)]
            {
                use std::os::windows::ffi::OsStringExt;
                OsString::from_wide(&[0xd800, b'x' as u16])
            }
        };
        let mut child = spawn_gev(
            extension_command(&layout)
                .args(["ext", "run", "example", "read", "a b", "--", ""])
                .arg(&unusual)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&[0, 255, b'\n'])
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert_eq!(
            result.status.code(),
            Some(if cfg!(windows) { 513 } else { 37 }),
            "{}",
            stderr(&result)
        );
        for arg in ["a b".as_bytes(), b"--", b"", unusual.as_encoded_bytes()] {
            assert!(
                stdout(&result).contains(&format!("arg={arg:?}\n")),
                "{}",
                stdout(&result)
            );
        }
        assert!(stdout(&result).contains("stdin=[0, 255, 10]"));
        assert!(stdout(&result).contains("resource=fixture-data"));
        let stderr = stderr(&result);
        assert!(stderr.contains("secret=None"), "{stderr}");
        let cwd = stderr
            .lines()
            .find_map(|line| line.strip_prefix("cwd="))
            .unwrap();
        let data = stderr
            .lines()
            .find_map(|line| line.strip_prefix("data="))
            .unwrap();
        assert_eq!(canonical(Path::new(cwd)), canonical(&layout.root));
        assert_eq!(
            canonical(Path::new(data)),
            canonical(&layout.root.join(".config/gev/extension-data/example"))
        );
    }

    #[test]
    fn alias_registration_is_explicit_and_stale_aliases_fail_before_stdin() {
        let layout = Layout::new("extension-alias");
        stage_extension(&layout, "example");
        let binding = "id = 'example'\ncommand = 'probe'\n";
        write_alias(&layout, "ocr", binding);
        write_alias(&layout, "model", binding);
        write_alias(
            &layout,
            "broken",
            "id = 'example'\nid = 'other'\ncommand = 'probe'\n",
        );
        write_alias(&layout, "stale", "id = 'absent'\ncommand = 'probe'\n");

        for (args, code, expected) in [
            (
                &["ocr", "screen shot.png"][..],
                0,
                "ran without reading stdin",
            ),
            (&["model", "--help"], 0, "provider and model settings"),
            (&["probe", "--help"], 2, "flags must lead the question"),
            (&["stale"], 1, "extension 'absent' is not installed"),
            (&["broken"], 1, "alias 'broken'"),
            (
                &["ext", "run", "example", "absent"],
                1,
                "does not declare command",
            ),
            (&["ext", "run", "con", "probe"], 2, "invalid extension ID"),
            (&["sample.rs"], 2, "looks like a file path"),
            (
                &[
                    "--file",
                    "sample.rs",
                    "--provider",
                    "test",
                    "-c",
                    "list files",
                ],
                2,
                "--file does not apply",
            ),
            (&["--file", "-c", "list files"], 2, "--file does not apply"),
            (
                &["-c", "list files", "--file", "sample.rs"],
                2,
                "--file does not apply",
            ),
        ] {
            let mut command = extension_command(&layout);
            command.args(args);
            let result = output_with_open_input(&mut command);
            assert_eq!(
                result.status.code(),
                Some(code),
                "{args:?}: {}",
                stderr(&result)
            );
            assert!(
                stdout(&result).contains(expected) || stderr(&result).contains(expected),
                "{args:?}: {}",
                stderr(&result)
            );
        }
    }

    #[test]
    fn extension_validates_manifest_resources_and_environment_approval() {
        let layout = Layout::new("extension-validation");
        let package = stage_extension(&layout, "example");
        let manifest = extension_manifest("example");
        for (content, expected) in [
            (
                manifest.replace("contract = 1", "contract = 42"),
                "unsupported contract version 42",
            ),
            (
                manifest.replace(env!("GEV_BUILD_TARGET"), "other-target"),
                "does not support target",
            ),
            (
                manifest.replace("data/defaults.txt", "../outside"),
                "invalid package path",
            ),
            (
                manifest.replace("data/defaults.txt", "data/aux.txt"),
                "invalid package path",
            ),
            (
                manifest.replace("data/defaults.txt", "Bin/defaults.txt"),
                "conflicting package path",
            ),
            (
                manifest.replace("bin/fixture", "bin/missing"),
                "executable is unavailable",
            ),
            (
                manifest.replace("data/defaults.txt", "data/missing"),
                "resource 'data/missing' is unavailable",
            ),
            (
                manifest.replace("version =", "inherit_env = true\nversion ="),
                "unknown field",
            ),
        ] {
            std::fs::write(package.join("extension.toml"), content).unwrap();
            let result = output_gev(
                extension_command(&layout).args(["ext", "run", "example", "probe"]),
            )
            .unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert!(stderr(&result).contains(expected), "{}", stderr(&result));
        }
        std::fs::write(package.join("extension.toml"), manifest).unwrap();
        std::fs::write(
            package.parent().unwrap().join(".inherit-environment"),
            "inherit\n",
        ).unwrap();
        let result = output_gev(
            extension_command(&layout).args(["ext", "run", "example", "read"]),
        )
        .unwrap();
        assert_eq!(
            result.status.code(),
            Some(if cfg!(windows) { 513 } else { 37 })
        );
        assert!(stderr(&result).contains("secret=Some(\"ambient-value\")"));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unix_extension_maps_signals_and_rejects_links_and_malformed_executables() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let layout = Layout::new("extension-unix");
        let package = stage_extension(&layout, "example");
        let run = |name| {
            output_gev(extension_command(&layout).args(["ext", "run", "example", name])).unwrap()
        };
        assert_eq!(run("stop").status.code(), Some(143));
        let resource = package.join("data/defaults.txt");
        std::fs::remove_file(&resource).unwrap();
        symlink("/dev/null", &resource).unwrap();
        let result = run("probe");
        assert_eq!(result.status.code(), Some(1));
        assert!(stderr(&result).contains("unsafe or unexpected file type"));
        std::fs::remove_file(&resource).unwrap();
        std::fs::write(resource, "fixture-data").unwrap();

        let executable = package.join("bin/fixture");
        #[cfg(target_os = "linux")]
        let malformed = b"\x7fELF\nprintf ran > interpreter-ran\n";
        #[cfg(target_os = "macos")]
        let malformed = b"\xcf\xfa\xed\xfe\nprintf ran > interpreter-ran\n";
        std::fs::write(&executable, malformed).unwrap();
        std::fs::set_permissions(executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let result = run("probe");
        assert_eq!(result.status.code(), Some(1));
        assert!(!layout.root.join("interpreter-ran").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_extension_preflight_checks_macho_type_and_target_slice() {
        use std::os::unix::fs::PermissionsExt;

        let layout = Layout::new("extension-macho");
        let source = layout.root.join("source");
        write_extension_package(&source, "example");
        let executable = source.join("bin/fixture");
        let fixture = layout.root.join("fixture.c");
        std::fs::write(&fixture, "int main(void) { return 41; }").unwrap();
        let compile = |options: &[&str]| {
            std::fs::remove_file(&executable).unwrap();
            let result = Command::new("clang")
                .args(options)
                .arg(&fixture)
                .arg("-o")
                .arg(&executable)
                .output()
                .unwrap();
            assert!(result.status.success(), "{}", stderr(&result));
        };
        let reject = || {
            let result = output_gev(&mut install(&layout, &source, false)).unwrap();
            assert_eq!(result.status.code(), Some(1), "{}", stderr(&result));
            assert!(stderr(&result).contains("expected a native executable"));
            assert_registry_entries(&layout, &[".registry.lock"]);
        };

        std::fs::write(&executable, "#!/bin/sh\nexit 19\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        reject();
        compile(&["-dynamiclib"]);
        reject();
        let foreign = if cfg!(target_arch = "aarch64") {
            "x86_64"
        } else {
            "arm64"
        };
        compile(&["-arch", foreign]);
        reject();
        compile(&["-arch", "x86_64", "-arch", "arm64"]);
        let universal = std::fs::read(&executable).unwrap();
        std::fs::write(&executable, &universal[..8]).unwrap();
        reject();
        std::fs::remove_file(&executable).unwrap();
        std::fs::write(&executable, universal).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();

        // Quarantine a resource to keep launch independent of Gatekeeper policy.
        let resource = source.join("data/defaults.txt");
        let attribute = "com.apple.quarantine";
        let value = "0081;60000000;gev-native-test;";
        assert!(Command::new("xattr")
            .args(["-w", attribute, value])
            .arg(resource)
            .status()
            .unwrap()
            .success());
        let installed = output_gev(&mut install(&layout, &source, false)).unwrap();
        assert_eq!(installed.status.code(), Some(0), "{}", stderr(&installed));
        let resource = layout
            .root
            .join(".config/gev/extensions/example/package/data/defaults.txt");
        let copied = Command::new("xattr")
            .args(["-p", attribute])
            .arg(resource)
            .output()
            .unwrap();
        assert!(copied.status.success(), "{}", stderr(&copied));
        assert_eq!(String::from_utf8_lossy(&copied.stdout).trim(), value);
        let output = output_gev(
            extension_command(&layout).args(["ext", "run", "example", "probe"]),
        )
        .unwrap();
        assert_eq!(output.status.code(), Some(41), "{}", stderr(&output));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_case_folded_paths_do_not_register_ids_or_aliases() {
        let layout = Layout::new("extension-case");
        let config = layout.root.join(".config/gev");
        let foreign = config.join("extensions/Example/package");
        write_extension_package(&foreign, "example");
        let list = output_gev(extension_command(&layout).args(["ext", "list"])).unwrap();
        assert_eq!(list.status.code(), Some(0), "{}", stderr(&list));
        assert!(list.stdout.is_empty());
        for args in [
            &["ext", "run", "example", "probe"][..],
            &["ext", "remove", "example"][..],
        ] {
            let result = output_gev(extension_command(&layout).args(args)).unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert!(stderr(&result).contains("extension 'example' is not installed"));
        }
        assert!(foreign.join("extension.toml").is_file());

        stage_extension(&layout, "other");
        let aliases = config.join("extension-aliases");
        std::fs::create_dir(&aliases).unwrap();
        let definition = "id = 'other'\ncommand = 'probe'\n";
        std::fs::write(aliases.join("Shortcut.toml"), definition).unwrap();
        let shortcut = || {
            output_gev(extension_command(&layout).args(["shortcut", "--unexpected-option"])).unwrap()
        };
        let ignored = shortcut();
        assert_eq!(ignored.status.code(), Some(2), "{}", stderr(&ignored));
        std::fs::remove_file(aliases.join("Shortcut.toml")).unwrap();
        std::fs::write(aliases.join("shortcut.toml"), definition).unwrap();
        let invoked = shortcut();
        assert_eq!(invoked.status.code(), Some(0), "{}", stderr(&invoked));
        assert_eq!(invoked.stdout, b"ran without reading stdin\n");
    }
}

// ---- Delegation: argv integrity ------------------

#[test]
fn open_forwards_argv_verbatim_including_spaces() {
    let layout = Layout::new("open-argv");
    layout.stage_editor(true);
    let record = layout.record_path("record.txt");
    let record_str = record.display().to_string();
    let output = layout.run(
        &["open", "some dir/my file.rs", "--compact", "plain.rs"],
        &layout.path_dir,
        &[("FAKE_EDITOR_RECORD", &record_str)],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let rec = read_record(&record);
    assert_eq!(
        rec.args,
        ["some dir/my file.rs", "--compact", "plain.rs"],
        "every argument after `open` arrives unchanged — the spaced path is ONE argument"
    );
}

#[test]
fn new_forwards_as_new_plus_the_path() {
    let layout = Layout::new("new-argv");
    layout.stage_editor(true);
    let record = layout.record_path("record.txt");
    let record_str = record.display().to_string();
    let output = layout.run(
        &["new", "brand new.rs"],
        &layout.path_dir,
        &[("FAKE_EDITOR_RECORD", &record_str)],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let rec = read_record(&record);
    assert_eq!(
        rec.args,
        ["new", "brand new.rs"],
        "gev-editor receives its own `new` route, path intact"
    );
}

// ---- Delegation: exit codes ----------------------

#[test]
fn exit_codes_propagate_exactly() {
    let layout = Layout::new("exit-codes");
    layout.stage_editor(true);
    for code in [0, 2, 7] {
        let record = layout.record_path(&format!("record-{code}.txt"));
        let record_str = record.display().to_string();
        let code_str = code.to_string();
        let output = layout.run(
            &["open", "x.rs"],
            &layout.path_dir,
            &[
                ("FAKE_EDITOR_RECORD", &record_str),
                ("FAKE_EDITOR_EXIT", &code_str),
            ],
        );
        assert_eq!(
            output.status.code(),
            Some(code),
            "a companion exit of {code} is gev's own exit code: {}",
            stderr(&output)
        );
        assert!(record.exists(), "the companion ran for code {code}");
    }
}

// ---- Discovery: precedence and absence -----------

#[test]
fn registered_editor_wins_over_sibling_and_path() {
    let layout = Layout::new("precedence");
    let editor = layout.stage_editor(true);
    layout.plant_sibling();
    layout.plant_on_path();
    for args in [
        &["open", "x.rs"][..],
        &["ext", "run", "gev-editor", "open", "x.rs"][..],
    ] {
        let record = layout.record_path("record.txt");
        let output = layout.run(
            args,
            &layout.path_dir,
            &[("FAKE_EDITOR_RECORD", record.to_str().unwrap())],
        );
        assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
        let rec = read_record(&record);
        assert_eq!(canonical(Path::new(&rec.exe)), canonical(&editor));
        assert_eq!(rec.args, ["x.rs"]);
        std::fs::remove_file(record).unwrap();
    }
}

#[test]
fn editor_bindings_keep_a_restricted_installation_restricted() {
    let layout = Layout::new("restricted");
    layout.stage_editor(false);
    let record = layout.record_path("must-not-be-written.txt");
    for args in [
        &["open", "x.rs"][..],
        &["new", "x.rs"][..],
        &["ext", "run", "gev-editor", "open", "x.rs"][..],
    ] {
        let output = layout.run(
            args,
            &layout.path_dir,
            &[
                ("FAKE_EDITOR_RECORD", record.to_str().unwrap()),
                ("FAKE_EDITOR_EXIT", "7"),
            ],
        );
        assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
        assert!(
            !record.exists(),
            "the restricted editor did not receive the parent's record path"
        );
    }
}

#[test]
fn missing_editor_ignores_sibling_and_path() {
    let layout = Layout::new("absent");
    layout.plant_sibling();
    layout.plant_on_path();
    let record = layout.record_path("must-not-be-written.txt");
    for verb in ["open", "new"] {
        let output = layout.run(
            &[verb, "x.rs"],
            &layout.path_dir,
            &[("FAKE_EDITOR_RECORD", record.to_str().unwrap())],
        );
        assert_eq!(output.status.code(), Some(1));
        let err = stderr(&output);
        assert!(err.contains("extension 'gev-editor' is not installed"), "{err}");
        assert!(err.contains("extension.toml"), "{err}");
        assert!(output.stdout.is_empty());
        assert!(!record.exists());
    }
}

// ---- The boundary: no shell, ever ----------------

#[test]
fn the_cli_source_never_invokes_a_shell() {
    // Keep subprocess invocation argv-only at the source boundary.
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    let mut stack = vec![src];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    assert!(!files.is_empty(), "the source walk found the package");
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        for pattern in [
            "Command::new(\"sh\")",
            "Command::new(\"cmd\")",
            "cmd /C",
            "sh -c",
            ".arg(\"-c\")",
        ] {
            assert!(
                !text.contains(pattern),
                "{} invokes a shell ({pattern})",
                file.display()
            );
        }
    }
}

// ---- Lite: no companion, full AI function --------
//
// The provider stub and stored home below are the
// cli_ask.rs fixture shape, restated for this
// file: a BLOCKING listener and blocking reads,
// dropped connections counted.

fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Stub {
    base_url: String,
    addr: std::net::SocketAddr,
    heads: Arc<Mutex<Vec<String>>>,
    dropped: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn json_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

fn sse_reply(text: &str) -> String {
    let body = format!(
        "data: {{\"choices\": [{{\"delta\": {{\"content\": \"{}\"}}}}]}}\n\ndata: {{\"choices\": [], \"usage\": {{\"prompt_tokens\": 42, \"completion_tokens\": 6}}}}\n\ndata: [DONE]\n\n",
        json_escape(text)
    );
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn serve_connection(
    stream: &mut std::net::TcpStream,
    chat_response: &str,
    seen_heads: &Mutex<Vec<String>>,
) -> bool {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut body_at = None;
    while body_at.is_none() {
        match stream.read(&mut chunk) {
            Ok(0) => return true,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find(&buf, b"\r\n\r\n") {
                    body_at = Some(pos + 4);
                }
            }
            Err(_) => return true,
        }
    }
    let body_at = body_at.unwrap();
    let head = String::from_utf8_lossy(&buf[..body_at]).to_string();
    let len: usize = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse().ok())
        })
        .unwrap_or(0);
    while buf.len() < body_at + len {
        match stream.read(&mut chunk) {
            Ok(0) => return false,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return false,
        }
    }
    if head.lines().next().is_some_and(|line| line.contains("/models")) {
        let body = "{\"data\":[]}";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        return true;
    }
    lock_unpoisoned(seen_heads).push(head);
    stream.write_all(chat_response.as_bytes()).is_ok() && stream.flush().is_ok()
}

fn start_stub(reply_text: &str) -> Stub {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let dropped = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let seen_heads = heads.clone();
    let dropped_count = dropped.clone();
    let stop_flag = stop.clone();
    let chat_response = sse_reply(reply_text);
    let handle = std::thread::spawn(move || {
        while !stop_flag.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(_) => break,
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            if !serve_connection(&mut stream, &chat_response, &seen_heads) {
                dropped_count.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    Stub {
        base_url: format!("http://{addr}/v1"),
        addr,
        heads,
        dropped,
        stop,
        handle: Some(handle),
    }
}

impl Stub {
    fn heads(&self) -> Vec<String> {
        lock_unpoisoned(&self.heads).clone()
    }
    fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

const SECRET: &str = "<redacted>";
const REPLY: &str = "Alpha answers without any companion.";

#[test]
fn lite_ask_works_with_no_companion_anywhere() {
    // Lite, pinned: the layout's gev has NO
    // sibling gev-editor and PATH is an empty
    // directory, and the ask route is fully
    // functional anyway — the companion's absence
    // costs only open/new, never the AI routes.
    let stub = start_stub(REPLY);
    let layout = Layout::new("lite");

    // A stored home staged through the management
    // layer, as in cli_ask.rs.
    let home = layout.root.join("home");
    let cfg = home.join(".config").join("gev");
    std::fs::create_dir_all(&cfg).unwrap();
    gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(&cfg).unwrap();
    let ai = cfg.join("ai.toml");
    let state = cfg.join("state.toml");
    std::fs::write(&ai, "[gevcard]\nstorage = \"file\"\n").unwrap();
    let id = gev_ai::manage::generate_credential_id(&ai, &state, "Cli Alpha");
    let provider = Provider {
        name: "Cli Alpha".to_string(),
        base_url: stub.base_url.clone(),
        model: "stub/alpha-1".to_string(),
        api_key_env: String::new(),
        auth: AuthMethod::Stored,
        credential: id.clone(),
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state, &provider);
    assert!(matches!(
        outcome.definition,
        AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
    ));
    assert!(matches!(outcome.selection, SelectionHalf::Landed { .. }));
    let envelope = CredentialEnvelope::new(stub.base_url.clone(), SECRET).unwrap();
    let outcome =
        gev_ai::manage::setup_credential(&ai, PlaintextConsent::Approved, &id, &envelope)
            .expect("the setup wrapper runs");
    assert!(matches!(outcome, SetupOutcome::Complete { .. }));

    let home_str = home.display().to_string();
    let output = layout.run(
        &["What does alpha do?"],
        &layout.empty_dir,
        &[("HOME", &home_str), ("USERPROFILE", &home_str)],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let heads = stub.heads();
    assert_eq!(heads.len(), 1, "the ask reached the provider exactly once");
    assert!(
        heads[0]
            .to_ascii_lowercase()
            .contains(&format!("bearer {SECRET}")),
        "the stored credential was sent"
    );
    assert_eq!(stub.dropped(), 0);

    for broken in [false, true] {
        if broken {
            let executable = layout.stage_editor(false);
            std::fs::remove_file(executable).unwrap();
        }
        for verb in ["open", "new"] {
            let output = layout.run(&[verb, "x.rs"], &layout.empty_dir, &[("HOME", &home_str)]);
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stdout.is_empty());
            let expected = if broken { "executable is unavailable" } else { "is not installed" };
            assert!(stderr(&output).contains(expected), "{}", stderr(&output));
        }
    }
    assert_eq!(stub.heads().len(), 1, "the editor failures never contact the provider");
    assert_eq!(stub.dropped(), 0);
    let output = layout.run(&["--version"], &layout.empty_dir, &[]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "gev 0.1.0\n");
}

// ---- A8g: the clean-home end-to-end sequence --------
//
// The whole product surface in one home, in order —
// the scripted form of docs/archive/checkpoints/A8-MANUAL-VERIFICATION.md:
// a clean home refuses; configuration staged
// through the shared management layer (the layer
// the editor writes through) answers; the model
// verbs read and switch; the editor's own
// resolution machinery reads the CLI's switch back
// (interoperability, both directions, at the
// integrated tip); open dispatches the registered editor;
// the pipe shapes and --file answer; a --log run
// leaves a log tree with no credential in it; and
// the viewer's own state keys — seeded before any
// AI write — survive every step (cross-process
// state preservation).

const BETA_SECRET: &str = "sk-beta-1t2u3v4w5x6y7z8a9b0c";

fn stage_provider(
    ai: &Path,
    state: &Path,
    stub: &Stub,
    name: &str,
    model: &str,
    secret: &str,
) {
    let id = gev_ai::manage::generate_credential_id(ai, state, name);
    let provider = Provider {
        name: name.to_string(),
        base_url: stub.base_url.clone(),
        model: model.to_string(),
        api_key_env: String::new(),
        auth: AuthMethod::Stored,
        credential: id.clone(),
    };
    let outcome = gev_ai::manage::add_provider(ai, state, &provider);
    assert!(matches!(
        outcome.definition,
        AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
    ));
    let envelope = CredentialEnvelope::new(stub.base_url.clone(), secret).unwrap();
    let outcome =
        gev_ai::manage::setup_credential(ai, PlaintextConsent::Approved, &id, &envelope)
            .expect("the setup wrapper runs");
    assert!(matches!(outcome, SetupOutcome::Complete { .. }));
}

#[test]
fn a8g_clean_home_end_to_end_sequence() {
    let stub = start_stub(REPLY);
    let layout = Layout::new("a8g-e2e");
    let home = layout.root.join("home");
    let cfg_dir = home.join(".config").join("gev");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(&cfg_dir).unwrap();
    layout.stage_editor(true);
    let ai = cfg_dir.join("ai.toml");
    let state = cfg_dir.join("state.toml");
    let home_str = home.display().to_string();
    let env_home: [(&str, &str); 2] = [("HOME", &home_str), ("USERPROFILE", &home_str)];
    let path = &layout.path_dir;

    // Step 0 — clean home: the ask is a named
    // refusal and nothing reaches the provider.
    let out = layout.run(&["What does alpha do?"], path, &env_home);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", stderr(&out));
    assert!(stub.heads().is_empty(), "no request from an unconfigured home");

    // The viewer's own state keys land BEFORE any
    // AI write (the editor owner's triple, in its
    // canonical head-of-file shape).
    std::fs::write(&state, "preset = \"Matrix\"\ncompact = true\ncomments = false\n").unwrap();
    std::fs::write(&ai, "[gevcard]\nstorage = \"file\"\n").unwrap();

    // Step 1 — two providers staged through the
    // shared management layer; Alpha selected.
    stage_provider(&ai, &state, &stub, "Cli Alpha", "stub/alpha-1", SECRET);
    stage_provider(&ai, &state, &stub, "Cli Beta", "stub/beta-1", BETA_SECRET);
    let outcome = gev_ai::manage::select_provider(&ai, &state, "Cli Alpha");
    assert!(
        matches!(outcome, gev_ai::manage::SelectOutcome::Landed { .. }),
        "the selection lands on Alpha: {outcome:?}"
    );

    // Step 2 — the ask answers through Alpha: its
    // bearer token is the one on the wire.
    let out = layout.run(&["What does alpha do?"], path, &env_home);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), format!("{REPLY}\n"));
    let heads = stub.heads();
    assert_eq!(heads.len(), 1);
    assert!(
        heads[0].to_ascii_lowercase().contains(&format!("bearer {SECRET}")),
        "Alpha's credential was sent"
    );

    // Step 3 — the model verbs read the staged
    // configuration.
    let out = layout.run(&["model", "list"], path, &env_home);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    let list = stdout(&out);
    assert!(list.contains("Cli Alpha") && list.contains("Cli Beta"), "both listed: {list}");
    assert!(!list.contains(SECRET) && !list.contains(BETA_SECRET), "no key in the list: {list}");
    let out = layout.run(&["model"], path, &env_home);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert!(stdout(&out).contains("Cli Alpha"), "status names the selection: {}", stdout(&out));

    // Step 4 — the CLI switches to Beta, and the
    // next ask rides Beta's credential.
    let out = layout.run(&["model", "use", "Cli Beta"], path, &env_home);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    let out = layout.run(&["Where does beta live?"], path, &env_home);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    let heads = stub.heads();
    assert_eq!(heads.len(), 2);
    assert!(
        heads[1].to_ascii_lowercase().contains(&format!("bearer {BETA_SECRET}")),
        "Beta's credential was sent after the switch"
    );

    // Step 5 — the editor's unified profile resolution reads the CLI's
    // profile selection back: interoperability, CLI → editor.
    let slice = gev_ai::aistate::load_from_path(&state);
    let profiles = cfg_dir.join("profiles");
    let profile = gev_ai::profile::load_profile_effective(&profiles, "default")
        .expect("the default profile loads");
    let resolved = gev_ai::profile::resolve_profile_config(
        &gev_ai::client::AiProviders::load_from(&ai),
        &slice,
        &profile,
    )
    .unwrap();
    assert_eq!(resolved.provider_name, "Cli Beta", "the editor resolves the CLI's selection");
    assert_eq!(resolved.model, "stub/beta-1");

    // Step 6 — open dispatches the registered editor with the path intact.
    let record = layout.record_path("a8g-open-record.txt");
    let record_str = record.display().to_string();
    let out = layout.run(
        &["open", "some file.rs"],
        path,
        &[("HOME", &home_str), ("USERPROFILE", &home_str), ("FAKE_EDITOR_RECORD", &record_str)],
    );
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    let rec = read_record(&record);
    assert_eq!(rec.args, ["some file.rs"], "the path arrived as one argument");

    // Step 7 — the pipe as the question.
    let out = layout.run_stdin(&[], path, &env_home, b"What does alpha do?");
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), format!("{REPLY}\n"));

    // Step 8 — the pipe as the document beside an
    // explicit question.
    let out = layout.run_stdin(
        &["Summarise this"],
        path,
        &env_home,
        b"Alpha builds the widget from field parts.",
    );
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), format!("{REPLY}\n"));

    // Step 9 — --file document context.
    let doc = layout.root.join("notes.txt");
    std::fs::write(&doc, "Alpha builds the widget.\n").unwrap();
    let doc_arg = doc.display().to_string();
    let out = layout.run(&["--file", &doc_arg, "Summarise this file"], path, &env_home);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), format!("{REPLY}\n"));

    // Step 10 — a --log run: a log tree lands, and
    // neither credential appears anywhere in it.
    // The registry fixture uses a canonical path, which carries a
    // verbatim prefix on Windows. Recording takes a native drive path
    // through its own handle-relative privacy checks.
    #[cfg(windows)]
    let logs = layout._guard.join("logs");
    #[cfg(not(windows))]
    let logs = layout.root.join("logs");
    let logs_str = logs.display().to_string();
    let out = layout.run(
        &["--log", "What does alpha do?"],
        path,
        &[("HOME", &home_str), ("USERPROFILE", &home_str), ("GEV_AI_LOG_DIR", &logs_str)],
    );
    assert_eq!(out.status.code(), Some(0), "stderr: {}", stderr(&out));
    assert!(logs.is_dir(), "log directory was not created: {}", stderr(&out));
    let mut stack = vec![logs.clone()];
    let mut log_files = Vec::new();
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap().flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                log_files.push(p);
            }
        }
    }
    assert!(
        log_files.iter().any(|p| p.ends_with("events.jsonl")),
        "the logged session recorded events: {log_files:?}"
    );
    for file in &log_files {
        let bytes = std::fs::read(file).unwrap();
        for secret in [SECRET, BETA_SECRET] {
            assert!(
                !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "a credential value appears in {}",
                file.display()
            );
        }
    }

    // Step 11 — the viewer's triple survived every
    // write the sequence made.
    let state_text = std::fs::read_to_string(&state).unwrap();
    assert!(state_text.contains("preset = \"Matrix\""), "viewer preset preserved: {state_text}");
    assert!(state_text.contains("compact = true"), "viewer compact preserved: {state_text}");
    assert!(state_text.contains("comments = false"), "viewer comments preserved: {state_text}");
    assert_eq!(stub.dropped(), 0);
}

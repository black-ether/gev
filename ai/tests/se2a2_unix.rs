#![cfg(unix)]

//! SE2a.2 Unix shell transport integration tests: resolver →
//! prepared request → `UnixProcessSpec` → SE2a.1 supervisor.
//!
//! All fixtures live in owned `gev_ai::temp::TestDir` directories
//! and all secrets are synthetic. The signal-policy tests run in
//! an isolated helper parent (this same test binary re-invoked
//! with `GEV_SE2A2_SIGNAL_HELPER` set) so the harness process's
//! own signal mask and dispositions are never modified.

use gev_ai::exec::unix_shell::{
    execute_prepared, resolve_unix_shell, spec_from_prepared, ShellSelection,
};
use gev_ai::exec::{
    build_child_environment, CleanupStatus, ExecControl, ExecDialect, ExecOutcome, ExecutionId,
    OutputLimits, PreparedExecRequest, RedactionConfig, ResolvedShell,
    DETERMINISTIC_ENV_ADDITIONS,
};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn s(text: &str) -> OsString {
    OsString::from(text)
}

fn capture(spec_req: &PreparedExecRequest, control: ExecControl) -> (gev_ai::exec::ExecResult, Vec<u8>) {
    let mut out: Vec<u8> = Vec::new();
    let result = execute_prepared(spec_req, control, |bytes| out.extend_from_slice(bytes));
    (result, out)
}

fn resolved_bash() -> ResolvedShell {
    let env = vec![(s("PATH"), s("/usr/bin:/bin"))];
    resolve_unix_shell(ShellSelection::Explicit("bash"), &env)
        .or_else(|_| resolve_unix_shell(ShellSelection::Auto, &env))
        .expect("a bash or sh must be resolvable on the test host")
}

fn request(command: &str, cwd: &Path, env: Vec<(OsString, OsString)>) -> PreparedExecRequest {
    PreparedExecRequest {
        execution_id: ExecutionId(1001),
        dispatch_id: gev_ai::exec::DispatchId::mint(),
        command: command.to_string(),
        shell: resolved_bash(),
        cwd: cwd.to_path_buf(),
        env,
        timeout: Duration::from_secs(10),
        timeout_clamped: false,
        output_limits: OutputLimits::default(),
        redaction: RedactionConfig::default(),
    }
}

fn base_env() -> Vec<(OsString, OsString)> {
    vec![(s("PATH"), s("/usr/bin:/bin"))]
}

#[test]
fn command_fidelity_quotes_dollars_hyphens_multiline_unicode_whitespace() {
    let dir = gev_ai::temp::TestDir::new("se2a2-fidelity");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();

    // Quotes and dollar signs reach the shell unaltered (one
    // argument, no extra interpolation layer in the transport).
    let req = request(
        "printf '%s|%s|%s' \"a 'b' c\" '$HOME literal' \"$((6 * 7))\"",
        &cwd,
        base_env(),
    );
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0), "out: {}", String::from_utf8_lossy(&out));
    assert_eq!(String::from_utf8_lossy(&out), "a 'b' c|$HOME literal|42");

    // Leading hyphens in the produced text and in the command's
    // own operands are data, not invocation options.
    let req = request("printf '%s' '-n --not-an-option -c'", &cwd, base_env());
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(String::from_utf8_lossy(&out), "-n --not-an-option -c");

    // Multiline, Unicode and significant whitespace survive.
    let req = request(
        "printf 'líne öné ✓\\n  spaced  \\nend'",
        &cwd,
        base_env(),
    );
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(String::from_utf8_lossy(&out), "líne öné ✓\n  spaced  \nend");

    // The working directory is the pinned cwd.
    let req = request("pwd", &cwd, base_env());
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(
        PathBuf::from(String::from_utf8_lossy(&out).trim()),
        cwd,
        "child must run in the pinned cwd"
    );
}

#[test]
fn leading_dash_plus_commands_are_command_text_and_gev_exec_stub_never_runs() {
    // SE2a.2 correction B1: the invocation is `-c -- <command>
    // gev-exec`. Without the `--`, a command string beginning
    // with `-`/`+` is consumed by the shell's own invocation
    // option parsing (`-n` silently exits 0, `--help` prints
    // shell usage) and `gev-exec` is promoted into the command
    // string role — executing a PATH-resolved stub of that name.
    let dir = gev_ai::temp::TestDir::new("se2a2-b1-stub");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let stub_dir = cwd.join("stubbin");
    std::fs::create_dir(&stub_dir).unwrap();
    let marker = cwd.join("stub-ran");
    let stub = stub_dir.join("gev-exec");
    std::fs::write(
        &stub,
        format!("#!/bin/sh\nprintf ran > {}\n", marker.display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let env = vec![(s("PATH"), s(&format!("{}:/usr/bin:/bin", stub_dir.display())))];

    for dialect_name in ["bash", "sh"] {
        let shell = resolve_unix_shell(ShellSelection::Explicit(dialect_name), &base_env())
            .unwrap_or_else(|e| panic!("{dialect_name} resolvable: {e}"));
        for command in ["-n", "+n", "-c", "--help", "-"] {
            let mut req = request(command, &cwd, env.clone());
            req.shell = shell.clone();
            let (result, out) = capture(&req, ExecControl::new());
            assert_eq!(
                result.outcome,
                ExecOutcome::Exited(127),
                "{dialect_name} command {command:?} must be command text (not an invocation option); out: {}",
                String::from_utf8_lossy(&out)
            );
            assert!(
                String::from_utf8_lossy(&out).contains(command),
                "{dialect_name} error must name the command text {command:?}: {}",
                String::from_utf8_lossy(&out)
            );
            assert!(
                !marker.exists(),
                "gev-exec stub must never execute ({dialect_name}, command {command:?})"
            );
        }
        // $0 for the command is the trailing operand, gev-exec.
        let mut req = request("printf %s \"$0\"", &cwd, env.clone());
        req.shell = shell.clone();
        let (result, out) = capture(&req, ExecControl::new());
        assert_eq!(result.outcome, ExecOutcome::Exited(0));
        assert_eq!(String::from_utf8_lossy(&out), "gev-exec");
        assert!(!marker.exists(), "gev-exec stub must never execute ($0 check)");
    }
}

#[test]
fn additions_cannot_restore_shell_init_end_to_end() {
    // SE2a.2 correction B4, end to end: a deterministic addition
    // that tries to reintroduce BASH_ENV/ENV pointing at a
    // startup script must be dropped by build_child_environment,
    // so the script's marker never appears and the command runs.
    let dir = gev_ai::temp::TestDir::new("se2a2-b4-additions");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let marker = cwd.join("addition-startup-ran");
    let script = cwd.join("addition-startup.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nprintf ran > {}\n", marker.display()),
    )
    .unwrap();
    let script_str = script.to_string_lossy().into_owned();
    let source = vec![(s("PATH"), s("/usr/bin:/bin"))];
    let env = build_child_environment(
        &source,
        &[],
        &[
            ("BASH_ENV", &script_str),
            ("ENV", &script_str),
            ("GEV_AI_LOG_DIR", "/tmp/addition-internal"),
            ("GIT_PAGER", "cat"),
        ],
    );
    let names: Vec<&OsStr> = env.iter().map(|(k, _)| k.as_os_str()).collect();
    assert!(!names.contains(&OsStr::new("BASH_ENV")), "addition restored BASH_ENV");
    assert!(!names.contains(&OsStr::new("ENV")), "addition restored ENV");
    assert!(!names.contains(&OsStr::new("GEV_AI_LOG_DIR")), "addition restored an internal");

    let req = request("printf ok", &cwd, env);
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(String::from_utf8_lossy(&out), "ok");
    assert!(!marker.exists(), "startup script reintroduced by an addition must not run");
}

/// Reduced-stack helper body (B2). Runs only when re-invoked by
/// `transport_limit_uses_runtime_arg_max_under_reduced_stack`
/// with `GEV_SE2A2_STACK_HELPER` set; returns immediately in a
/// normal run. Lowering `RLIMIT_STACK` lowers the kernel's
/// aggregate argv+env limit (Linux: `sysconf(_SC_ARG_MAX)` is a
/// quarter of the stack limit, capped); a representation that
/// fits the old static 2 MiB constant but exceeds the runtime
/// limit must be rejected before fork. Linux-only: the
/// stack/ARG_MAX coupling does not exist on macOS (its
/// `sysconf(_SC_ARG_MAX)` is a fixed 262,144 and the production
/// limit query is Linux-only), and Darwin's `setrlimit` rejects
/// lowering `RLIMIT_STACK` in a running process — the ungated
/// test failed on macos-15-intel at that `setrlimit`.
#[cfg(target_os = "linux")]
#[test]
fn reduced_stack_child() {
    if std::env::var_os("GEV_SE2A2_STACK_HELPER").is_none() {
        return;
    }
    let dir = gev_ai::temp::TestDir::new("se2a2-b2-stack");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let marker = cwd.join("reduced-stack-ran");
    // Fallback mode (B2-R): an LD_PRELOAD interposition forces
    // `sysconf(_SC_ARG_MAX)` to fail; the transport limit must
    // then be derived from this reduced stack limit (or the
    // request refused), never the old flat 2 MiB constant.
    let fallback_mode = std::env::var_os("GEV_SE2A2_STACK_FALLBACK").is_some();
    unsafe {
        let mut rl: libc::rlimit = std::mem::zeroed();
        assert_eq!(libc::getrlimit(libc::RLIMIT_STACK, &mut rl), 0);
        rl.rlim_cur = 1024 * 1024;
        assert_eq!(libc::setrlimit(libc::RLIMIT_STACK, &rl), 0);
        if fallback_mode {
            // Sanity: the interposition is really in force.
            assert_eq!(libc::sysconf(libc::_SC_ARG_MAX), -1);
        } else {
            // Sanity: the runtime query now reports the reduced limit.
            assert_eq!(libc::sysconf(libc::_SC_ARG_MAX), 262_144);
        }
    }
    // ~512 KiB of environment: fits the static 2 MiB aggregate
    // (the faulty implementation ran it), exceeds the runtime
    // usable capacity (262,144 - overhead reserve).
    let mut env = base_env();
    for i in 0..8 {
        env.push((s(&format!("GEV_STACK_{i}")), s(&"y".repeat(64 * 1024))));
    }
    let command = format!("printf ran > {}", marker.display());
    let req = request(&command, &cwd, env);
    let (result, _out) = capture(&req, ExecControl::new());
    match &result.outcome {
        ExecOutcome::SpawnFailed(reason) => {
            assert!(reason.contains("transport size"), "reason: {reason}");
            if fallback_mode {
                assert!(
                    reason.contains("getrlimit"),
                    "fallback path must name its getrlimit-derived source: {reason}"
                );
            }
        }
        other => panic!("oversized-for-runtime-limit request must be SpawnFailed, got {other:?}"),
    }
    assert!(!marker.exists(), "rejected request must never run (no fork side effect)");
}

#[cfg(target_os = "linux")]
#[test]
fn transport_limit_uses_runtime_arg_max_under_reduced_stack() {
    if std::env::var_os("GEV_SE2A2_STACK_HELPER").is_some() {
        return;
    }
    let exe = std::env::current_exe().expect("test binary path");
    let output = std::process::Command::new(&exe)
        .args(["--exact", "reduced_stack_child", "--nocapture", "--test-threads=1"])
        .env("GEV_SE2A2_STACK_HELPER", "1")
        .output()
        .expect("reduced-stack helper spawns");
    assert!(
        output.status.success(),
        "reduced-stack helper failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Fault-injection interposition library (SE2a.2-C1 corrections
/// B2-R / B3-R), loaded into a helper copy of this test binary via
/// `LD_PRELOAD`. It reproduces Hana's injections without any
/// production-code seam:
///
/// - `GEV_SE2A2_FORCE_SYSCONF_FAIL` set → `sysconf(_SC_ARG_MAX)`
///   returns -1/EINVAL (B2-R).
/// - `GEV_SE2A2_INJECT_SIGACTION="<signo>:<errno>"` set → a
///   *query* (`oldact` only) for that signal fails with that errno
///   (B3-R); installs and all other queries pass through.
///
/// All decisions are captured once in the constructor (which also
/// resolves the real symbols via `dlsym`), so the wrappers
/// themselves only read plain globals and call the real function —
/// nothing non-async-signal-safe is introduced into the forked
/// supervisor child's calls.
#[cfg(target_os = "linux")]
const INTERPOSE_C: &str = r#"
#define _GNU_SOURCE
#include <unistd.h>
#include <signal.h>
#include <dlfcn.h>
#include <errno.h>
#include <stdlib.h>
#include <string.h>

typedef long (*sysconf_fn)(int);
typedef int (*sigaction_fn)(int, const struct sigaction *, struct sigaction *);

static sysconf_fn real_sysconf_fn;
static sigaction_fn real_sigaction_fn;
static int force_sysconf_fail;
static int inj_signo = -1;
static int inj_errno;

__attribute__((constructor)) static void se2a2_interpose_init(void) {
    real_sysconf_fn = (sysconf_fn)dlsym(RTLD_NEXT, "sysconf");
    real_sigaction_fn = (sigaction_fn)dlsym(RTLD_NEXT, "sigaction");
    force_sysconf_fail = getenv("GEV_SE2A2_FORCE_SYSCONF_FAIL") != NULL;
    const char *inj = getenv("GEV_SE2A2_INJECT_SIGACTION");
    if (inj) {
        const char *colon = strchr(inj, ':');
        if (colon) {
            inj_signo = (int)strtol(inj, NULL, 10);
            inj_errno = (int)strtol(colon + 1, NULL, 10);
        }
    }
}

long sysconf(int name) {
    if (force_sysconf_fail && name == _SC_ARG_MAX) {
        errno = EINVAL;
        return -1;
    }
    return real_sysconf_fn(name);
}

int sigaction(int signum, const struct sigaction *act, struct sigaction *oldact) {
    if (act == NULL && signum == inj_signo) {
        errno = inj_errno;
        return -1;
    }
    return real_sigaction_fn(signum, act, oldact);
}
"#;

#[cfg(target_os = "linux")]
fn compile_interpose_lib(dir: &Path) -> PathBuf {
    let source = dir.join("se2a2_interpose.c");
    let lib = dir.join("se2a2_interpose.so");
    std::fs::write(&source, INTERPOSE_C).unwrap();
    let status = std::process::Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(&lib)
        .arg(&source)
        .arg("-ldl")
        .status()
        .expect("cc must be available to build the fault-injection library");
    assert!(status.success(), "fault-injection library must compile");
    lib
}

/// B2-R: with `sysconf(_SC_ARG_MAX)` forced to fail and the stack
/// limit reduced to 1 MiB, the old flat 2 MiB fallback overstated
/// capacity and a ~512 KiB request was spawned. The corrected
/// fallback derives the limit from `getrlimit(RLIMIT_STACK)`
/// (1 MiB / 4 = 256 KiB) and rejects the request before fork,
/// naming the derived source.
#[cfg(target_os = "linux")]
#[test]
fn transport_limit_fallback_derives_from_stack_when_sysconf_fails() {
    if std::env::var_os("GEV_SE2A2_STACK_HELPER").is_some() {
        return;
    }
    let dir = gev_ai::temp::TestDir::new("se2a2-b2r-fallback");
    let so = compile_interpose_lib(dir.path());
    let exe = std::env::current_exe().expect("test binary path");
    let output = std::process::Command::new(&exe)
        .args(["--exact", "reduced_stack_child", "--nocapture", "--test-threads=1"])
        .env("GEV_SE2A2_STACK_HELPER", "1")
        .env("GEV_SE2A2_STACK_FALLBACK", "1")
        .env("GEV_SE2A2_FORCE_SYSCONF_FAIL", "1")
        .env("LD_PRELOAD", &so)
        .output()
        .expect("fallback helper spawns");
    assert!(
        output.status.success(),
        "fallback helper failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Unprivileged-access helper body (B5). Runs only when
/// re-invoked under `setpriv` as `nobody` by
/// `resolver_access_check_skips_unusable_first_candidate_unprivileged`,
/// with `GEV_SE2A2_ACCESS_PATH` (PATH value) and
/// `GEV_SE2A2_ACCESS_UNUSABLE` (the unusable candidate path) set;
/// returns immediately in a normal run.
#[test]
fn access_helper_body() {
    let Ok(path_env) = std::env::var("GEV_SE2A2_ACCESS_PATH") else {
        return;
    };
    let unusable = PathBuf::from(
        std::env::var("GEV_SE2A2_ACCESS_UNUSABLE").expect("unusable candidate path"),
    );
    let expected = PathBuf::from(
        std::env::var("GEV_SE2A2_ACCESS_EXPECTED").expect("expected resolved path"),
    );
    assert_unusable_candidate_rejected(&path_env, &unusable, &expected);
}

/// The B5/B5-R assertions, shared by the root-owned `nobody`
/// helper and the self-owned mode-011 regression: the candidate
/// at `unusable` has at least one execute *bit* set (so a
/// bits-only check would accept it) but `access(2)` refuses it
/// for the executing identity. Discovery must skip it, explicit
/// selection must refuse it, and a pinned request must be
/// refused with no substitution — while the usable candidate
/// resolves and executes.
fn assert_unusable_candidate_rejected(path_env: &str, unusable: &Path, expected: &Path) {
    use std::os::unix::fs::PermissionsExt;
    // Fixture premise, verified for the executing identity: the
    // bits claim "executable", access(2) disagrees.
    let mode = std::fs::metadata(unusable).unwrap().permissions().mode();
    assert_ne!(
        mode & 0o111,
        0,
        "fixture premise: candidate must carry an execute bit (mode {mode:o})"
    );
    let c_path = std::ffi::CString::new(unusable.as_os_str().as_encoded_bytes()).unwrap();
    let access_rc = unsafe { libc::access(c_path.as_ptr(), libc::X_OK) };
    assert_eq!(
        access_rc, -1,
        "fixture premise: access(X_OK) must refuse the candidate for this identity"
    );

    let env = vec![(s("PATH"), s(path_env))];
    // Discovery skips the candidate this process cannot execute
    // and resolves the usable second candidate.
    let resolved = resolve_unix_shell(ShellSelection::Auto, &env)
        .expect("discovery must fall back to the usable candidate");
    assert_eq!(resolved.executable, expected, "discovery must skip the unusable candidate");
    assert_eq!(resolved.dialect, ExecDialect::Bash);
    // An explicit selection of the unusable candidate refuses.
    assert!(
        resolve_unix_shell(
            ShellSelection::Explicit(unusable.to_str().unwrap()),
            &env
        )
        .is_err(),
        "explicit unusable candidate must refuse"
    );
    // Post-dispatch: a pinned unusable executable is refused at
    // translation — never substituted with the usable candidate.
    let mut req = request(
        "printf ok",
        Path::new("/tmp"),
        vec![(s("PATH"), s(path_env))],
    );
    req.shell = ResolvedShell {
        dialect: ExecDialect::Bash,
        executable: unusable.to_path_buf(),
    };
    let (result, _out) = capture(&req, ExecControl::new());
    assert!(
        matches!(result.outcome, ExecOutcome::SpawnFailed(_)),
        "pinned unusable executable must be SpawnFailed, got {:?}",
        result.outcome
    );
    // The usable pinned candidate executes normally.
    let mut req = request(
        "printf ok",
        Path::new("/tmp"),
        vec![(s("PATH"), s(path_env))],
    );
    req.shell = resolved;
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(String::from_utf8_lossy(&out), "ok");
}

#[test]
fn resolver_access_check_skips_unusable_first_candidate_unprivileged() {
    // B5: permission *bits* lie — a root-owned mode-0100 file has
    // an execute bit set, so the old bits-only check accepted it,
    // but an unprivileged process gets EACCES. The resolver must
    // ask access(2) whether THIS process can execute it. This
    // parent runs as root (where access would succeed), so the
    // assertions run in a helper copy of this test binary under
    // setpriv as nobody. When root/setpriv is unavailable the
    // test self-skips with a printed reason.
    if std::env::var_os("GEV_SE2A2_ACCESS_PATH").is_some() {
        return;
    }
    let euid = unsafe { libc::geteuid() };
    if euid != 0 || !Path::new("/usr/bin/setpriv").exists() {
        eprintln!(
            "B5 unprivileged test skipped: needs root + setpriv to drop to nobody (euid {euid})"
        );
        return;
    }
    // Owned fixture under /tmp (TestDir's root is not traversable
    // by nobody); removed at the end of the test.
    let base = std::env::temp_dir().join(format!("se2a2-b5-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dir1 = base.join("first");
    let dir2 = base.join("second");
    std::fs::create_dir_all(&dir1).unwrap();
    std::fs::create_dir_all(&dir2).unwrap();
    use std::os::unix::fs::PermissionsExt;
    for d in [&base, &dir1, &dir2] {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // First candidate: a real file with owner-execute only,
    // owned by root — bits claim "executable", nobody cannot.
    let unusable = dir1.join("bash");
    std::fs::write(&unusable, b"#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&unusable, std::fs::Permissions::from_mode(0o100)).unwrap();
    // Second candidate: usable by everyone (symlink to real bash;
    // keeps its `bash` invocation name).
    let usable = dir2.join("bash");
    std::os::unix::fs::symlink("/bin/bash", &usable).unwrap();

    let helper = base.join("se2a2-access-helper");
    std::fs::copy(std::env::current_exe().unwrap(), &helper).unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();

    let path_env = format!("{}:{}", dir1.display(), dir2.display());
    let output = std::process::Command::new("/usr/bin/setpriv")
        .args([
            "--reuid=65534",
            "--regid=65534",
            "--clear-groups",
            helper.to_str().unwrap(),
            "--exact",
            "access_helper_body",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GEV_SE2A2_ACCESS_PATH", &path_env)
        .env("GEV_SE2A2_ACCESS_UNUSABLE", unusable.to_str().unwrap())
        .env("GEV_SE2A2_ACCESS_EXPECTED", usable.to_str().unwrap())
        .env("HOME", "/tmp")
        .output()
        .expect("setpriv helper spawns");
    let _ = std::fs::remove_dir_all(&base);
    assert!(
        output.status.success(),
        "unprivileged access helper failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// B5-R: a non-vacuous permission regression for ordinary
/// unprivileged CI runners. The old B5 test needed root +
/// setpriv to become `nobody`, so on a normal runner it printed
/// a skip line and still reported `ok` — exercising nothing.
///
/// The fixture here is a **self-owned** candidate with mode
/// `0o011` (`---x--x--x`): the permission bits carry execute
/// bits (group/other), so a bits-only check accepts the file —
/// but `access(2)` decides by the *owner* class for the file's
/// owner, and the owner bits are `---`, so the owner gets
/// EACCES. That bits-vs-access divergence is exercisable by the
/// file's own owner with no privileges at all:
///
/// - unprivileged (the ordinary CI case): the assertions run
///   in-process — no skip;
/// - root (this development VM): root's `access(2)` answers by
///   a different rule (any execute bit suffices), so the
///   fixture is chowned to `nobody` and the same assertions run
///   in the setpriv helper, where `nobody` is the owner;
/// - root without setpriv: prints its skip reason — the only
///   remaining skip path, and it is reported as a skip, never
///   as coverage.
#[test]
fn resolver_access_check_self_owned_mode011_candidate() {
    if std::env::var_os("GEV_SE2A2_ACCESS_PATH").is_some() {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let base = std::env::temp_dir().join(format!("se2a2-b5r-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dir1 = base.join("first");
    let dir2 = base.join("second");
    std::fs::create_dir_all(&dir1).unwrap();
    std::fs::create_dir_all(&dir2).unwrap();
    for d in [&base, &dir1, &dir2] {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // First candidate: self-owned, mode 011 — execute bits set
    // for group/other, no permissions at all for the owner.
    let unusable = dir1.join("bash");
    std::fs::write(&unusable, b"#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&unusable, std::fs::Permissions::from_mode(0o011)).unwrap();
    // Second candidate: usable by everyone.
    let usable = dir2.join("bash");
    std::os::unix::fs::symlink("/bin/bash", &usable).unwrap();
    let path_env = format!("{}:{}", dir1.display(), dir2.display());

    let euid = unsafe { libc::geteuid() };
    if euid != 0 {
        // Ordinary unprivileged runner: we own the candidate,
        // the owner class decides, the divergence holds here.
        assert_unusable_candidate_rejected(&path_env, &unusable, &usable);
        let _ = std::fs::remove_dir_all(&base);
        return;
    }
    if !Path::new("/usr/bin/setpriv").exists() {
        eprintln!(
            "B5-R self-owned test skipped: running as root without setpriv \
             cannot reproduce the owner-class access answer"
        );
        let _ = std::fs::remove_dir_all(&base);
        return;
    }
    // Root: hand the fixture to `nobody` so the helper process
    // is the file's owner, then run the shared assertions there
    // via the existing helper-body protocol.
    let c_unusable =
        std::ffi::CString::new(unusable.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(
        unsafe { libc::chown(c_unusable.as_ptr(), 65534, 65534) },
        0,
        "chown of the mode-011 fixture to nobody must succeed as root"
    );
    let helper = base.join("se2a2-access-helper");
    std::fs::copy(std::env::current_exe().unwrap(), &helper).unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let output = std::process::Command::new("/usr/bin/setpriv")
        .args([
            "--reuid=65534",
            "--regid=65534",
            "--clear-groups",
            helper.to_str().unwrap(),
            "--exact",
            "access_helper_body",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GEV_SE2A2_ACCESS_PATH", &path_env)
        .env("GEV_SE2A2_ACCESS_UNUSABLE", unusable.to_str().unwrap())
        .env("GEV_SE2A2_ACCESS_EXPECTED", usable.to_str().unwrap())
        .env("HOME", "/tmp")
        .output()
        .expect("setpriv helper spawns");
    let _ = std::fs::remove_dir_all(&base);
    assert!(
        output.status.success(),
        "self-owned mode-011 helper failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_exit_codes_including_genuine_127_and_signal_termination() {
    let dir = gev_ai::temp::TestDir::new("se2a2-exits");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();

    for (command, expected) in [
        ("exit 0", ExecOutcome::Exited(0)),
        ("exit 7", ExecOutcome::Exited(7)),
        // A genuine 127 produced by the shell itself (command not
        // found inside the command text) is an exit, NOT a
        // SpawnFailed: the transport distinguishes the two.
        ("definitely-not-a-command-gev-se2a2", ExecOutcome::Exited(127)),
        ("exit 127", ExecOutcome::Exited(127)),
    ] {
        let req = request(command, &cwd, base_env());
        let (result, _out) = capture(&req, ExecControl::new());
        assert_eq!(result.outcome, expected, "command: {command}");
        assert_eq!(result.cleanup, CleanupStatus::Complete);
        assert_eq!(result.execution_id, ExecutionId(1001));
    }

    // Signal termination of the shell itself is reported as such.
    let req = request("kill -TERM $$", &cwd, base_env());
    let (result, _out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Signalled(libc::SIGTERM));

    // A missing pinned executable is a proven pre-exec failure,
    // never an exit and never a substitution.
    let mut req = request("exit 0", &cwd, base_env());
    req.shell = ResolvedShell {
        dialect: ExecDialect::Bash,
        executable: PathBuf::from("/definitely/not/here/bash"),
    };
    let (result, _out) = capture(&req, ExecControl::new());
    assert!(
        matches!(result.outcome, ExecOutcome::SpawnFailed(_)),
        "missing pinned executable must be SpawnFailed, got {:?}",
        result.outcome
    );
}

#[test]
fn failing_command_with_side_effect_runs_exactly_once() {
    let dir = gev_ai::temp::TestDir::new("se2a2-once");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let marker = cwd.join("runs.txt");
    let command = format!(
        "printf 'ran\\n' >> {}; exit 3",
        marker.display()
    );
    let req = request(&command, &cwd, base_env());
    let (result, _out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(3));
    let contents = std::fs::read_to_string(&marker).unwrap();
    assert_eq!(contents, "ran\n", "side effect must happen exactly once (no retry, no second shell)");
}

#[test]
fn prepared_environment_is_passed_exactly_with_policy_applied_above() {
    let dir = gev_ai::temp::TestDir::new("se2a2-env");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let source: Vec<(OsString, OsString)> = vec![
        (s("PATH"), s("/opt/tool/bin:/usr/bin:/bin")),
        (s("VIRTUAL_ENV"), s("/home/tester/.venv")),
        (s("CONDA_PREFIX"), s("/opt/conda/envs/demo")),
        (s("PYTHONHOME"), s("/opt/python")),
        (s("MY_TOOL_HOME"), s("/opt/tool")),
        (s("BASH_ENV"), s("/tmp/should-not-run.sh")),
        (s("ENV"), s("/tmp/should-not-run.sh")),
        (s("GEV_AI_LOG_DIR"), s("/tmp/supervisor-internal")),
        (s("SYNTHETIC_API_KEY"), s("synthetic-secret-value")),
        (OsString::from_vec(vec![b'G', b'E', b'V', b'_', b'N', b'U']), OsString::from_vec(vec![0xff, 0xfe])),
        (s("GEV_TMP_DIR"), s("/tmp/gev-tmp-observed")),
    ];
    let env = build_child_environment(
        &source,
        &[s("SYNTHETIC_API_KEY")],
        DETERMINISTIC_ENV_ADDITIONS,
    );
    // Policy assertions on the prepared map itself.
    let names: Vec<&OsStr> = env.iter().map(|(k, _)| k.as_os_str()).collect();
    assert!(!names.contains(&OsStr::new("BASH_ENV")), "BASH_ENV removed by policy");
    assert!(!names.contains(&OsStr::new("ENV")), "ENV removed by policy");
    assert!(!names.contains(&OsStr::new("GEV_AI_LOG_DIR")), "supervisor internal removed by name");
    assert!(!names.contains(&OsStr::new("SYNTHETIC_API_KEY")), "credential excluded last");
    // GEV_TMP_DIR: SE2a.2 recorded it passing through with the
    // decision pending; SE2a.3 decision 6 resolves it as
    // REMOVAL from the prepared child environment.
    assert!(!names.contains(&OsStr::new("GEV_TMP_DIR")), "GEV_TMP_DIR removed by SE2a.3 decision 6");

    let req = request("exec /usr/bin/env", &cwd, env);
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    let text = String::from_utf8_lossy(&out).into_owned();
    for expected in [
        "PATH=/opt/tool/bin:/usr/bin:/bin",
        "VIRTUAL_ENV=/home/tester/.venv",
        "CONDA_PREFIX=/opt/conda/envs/demo",
        "PYTHONHOME=/opt/python",
        "MY_TOOL_HOME=/opt/tool",
        "GIT_PAGER=cat",
    ] {
        assert!(text.lines().any(|l| l == expected), "missing exact env line {expected:?} in:\n{text}");
    }
    assert!(
        !text.lines().any(|l| l.starts_with("GEV_TMP_DIR=")),
        "GEV_TMP_DIR must not reach the child (SE2a.3 decision 6):\n{text}"
    );
    for absent in ["BASH_ENV", "GEV_AI_LOG_DIR", "SYNTHETIC_API_KEY", "synthetic-secret-value"] {
        assert!(!text.contains(absent), "child env must not contain {absent:?}");
    }
    assert!(
        !text.lines().any(|l| l.starts_with("ENV=")),
        "child env must not contain an ENV entry:\n{text}"
    );
    // No ambient inheritance: a variable set only in this test
    // process (not in the prepared map) must not appear.
    assert!(!text.contains("CARGO="), "ambient parent env leaked into child:\n{text}");
    // Native non-UTF-8 value bytes survive byte-exactly.
    assert!(
        out.windows(9).any(|w| w == b"GEV_NU=\xff\xfe"),
        "non-UTF-8 env value must pass through byte-exactly"
    );
}

#[test]
fn bash_env_and_env_cannot_trigger_startup_code() {
    let dir = gev_ai::temp::TestDir::new("se2a2-startup");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let marker = cwd.join("startup-ran");
    let script = cwd.join("startup.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nprintf ran > {}\n", marker.display()),
    )
    .unwrap();

    // Through the preparation policy: BASH_ENV/ENV are removed
    // before the request is pinned, so the startup file cannot run.
    let source = vec![
        (s("PATH"), s("/usr/bin:/bin")),
        (s("BASH_ENV"), s(&script.to_string_lossy())),
        (s("ENV"), s(&script.to_string_lossy())),
    ];
    let env = build_child_environment(&source, &[], DETERMINISTIC_ENV_ADDITIONS);
    let req = request("printf ok", &cwd, env);
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(String::from_utf8_lossy(&out), "ok");
    assert!(!marker.exists(), "startup file must not run (bash dialect)");

    // For sh, even a hand-built prepared env carrying ENV cannot
    // trigger startup code: non-interactive sh does not read ENV.
    let sh = resolve_unix_shell(
        ShellSelection::Explicit("sh"),
        &[ (s("PATH"), s("/usr/bin:/bin")) ],
    )
    .expect("sh resolvable");
    let mut req = request("printf ok", &cwd, vec![
        (s("PATH"), s("/usr/bin:/bin")),
        (s("ENV"), s(&script.to_string_lossy())),
    ]);
    req.shell = sh;
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::Exited(0));
    assert_eq!(String::from_utf8_lossy(&out), "ok");
    assert!(!marker.exists(), "ENV must not run under non-interactive sh");
}

#[test]
fn oversized_transport_and_invalid_input_fail_before_spawn_without_leaks() {
    let dir = gev_ai::temp::TestDir::new("se2a2-limits");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let marker = cwd.join("should-not-exist");

    // Oversized environment: many in-limit entries whose aggregate
    // exceeds transport capacity. The failure is SpawnFailed
    // (provably never ran — the side-effect marker proves it) and
    // the reason carries sizes, never env content.
    let mut env = base_env();
    for i in 0..80 {
        env.push((s(&format!("GEV_BIG_{i}")), s(&"x".repeat(64 * 1024))));
    }
    env.push((s("GEV_CANARY"), s("canary-secret-value")));
    let command = format!("printf ran > {}", marker.display());
    let req = request(&command, &cwd, env);
    let (result, _out) = capture(&req, ExecControl::new());
    match &result.outcome {
        ExecOutcome::SpawnFailed(reason) => {
            assert!(!reason.contains("canary-secret-value"), "reason leaks env content: {reason}");
            assert!(!reason.contains("GEV_CANARY"), "reason leaks env name: {reason}");
        }
        other => panic!("oversized env must be SpawnFailed, got {other:?}"),
    }
    assert!(!marker.exists(), "oversized request must never run");

    // Embedded NUL in the command fails at spawn representation,
    // content-free.
    let mut req = request("printf ran", &cwd, base_env());
    req.command = "printf a\0b CANARY".to_string();
    let (result, _) = capture(&req, ExecControl::new());
    match result.outcome {
        ExecOutcome::SpawnFailed(reason) => {
            assert!(reason.contains("NUL"), "{reason}");
            assert!(!reason.contains("CANARY"), "{reason}");
        }
        other => panic!("NUL command must fail at spawn, got {other:?}"),
    }

    // A command beyond the per-string transport limit is a transport
    // SpawnFailed; OS/shell limits surface the same way.
    let mut req = request("", &cwd, base_env());
    req.command = format!("printf {}", "a".repeat(128 * 1024));
    let (result, _out) = capture(&req, ExecControl::new());
    assert!(
        matches!(result.outcome, ExecOutcome::SpawnFailed(_)),
        "over-transport-limit command must be SpawnFailed, got {:?}",
        result.outcome
    );
}

#[test]
fn timeout_domain_and_pre_spawn_cancellation() {
    let dir = gev_ai::temp::TestDir::new("se2a2-timeout");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();

    // Zero timeout is out of domain; a timeout beyond the former
    // harness ceiling is honored as given.
    let mut req = request("exit 0", &cwd, base_env());
    req.timeout = Duration::ZERO;
    assert!(spec_from_prepared(&req).is_err());
    req.timeout = Duration::from_secs(601);
    req.timeout_clamped = false;
    let spec = spec_from_prepared(&req).unwrap();
    assert_eq!(spec.timeout, Duration::from_secs(601));
    assert!(!spec.timeout_clamped);

    // Pre-spawn cancellation: nothing runs.
    let marker = cwd.join("cancelled-ran");
    let command = format!("printf ran > {}", marker.display());
    let req = request(&command, &cwd, base_env());
    let control = ExecControl::new();
    control.cancel();
    let (result, _out) = capture(&req, control);
    assert_eq!(result.outcome, ExecOutcome::Cancelled);
    assert!(!marker.exists(), "cancelled-before-spawn request must not run");

    // A short prepared timeout still times out through the
    // supervisor (low-level behaviour unchanged).
    let mut req = request("sleep 5", &cwd, base_env());
    req.timeout = Duration::from_millis(300);
    let (result, _out) = capture(&req, ExecControl::new());
    assert_eq!(result.outcome, ExecOutcome::TimedOut);
    assert_eq!(result.cleanup, CleanupStatus::Complete);
}

// ----------------------------------------------------------------
// Signal policy: isolated helper parent
// ----------------------------------------------------------------

/// Helper-parent body. Runs only when re-invoked by
/// `child_signal_state_is_sanitised_and_parent_state_preserved`
/// with `GEV_SE2A2_SIGNAL_HELPER=<mode>`; in a normal test run it
/// returns immediately.
#[test]
fn signal_helper_parent() {
    let Ok(mode) = std::env::var("GEV_SE2A2_SIGNAL_HELPER") else {
        return;
    };
    let dir = gev_ai::temp::TestDir::new("se2a2-signal-helper");
    let cwd = std::fs::canonicalize(dir.path()).unwrap();

    unsafe {
        match mode.as_str() {
            "ignore" => {
                libc::signal(libc::SIGTERM, libc::SIG_IGN);
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            }
            "eio" => {
                // SE2a.2-C1 correction B3-R: SIGTERM is ignored
                // here, and an LD_PRELOAD interposition (see the
                // parent test) makes the supervisor child's
                // *query* of SIGTERM fail with EIO. SIGTERM is not
                // a reserved signal, so the corrected child must
                // report the failure through the stage-7 handshake
                // instead of silently skipping the signal.
                libc::signal(libc::SIGTERM, libc::SIG_IGN);
            }
            "rt" => {
                // SE2a.2 correction B3: realtime signals must be
                // sanitised too — the faulty implementation only
                // covered signals 1..=31, so an ignored realtime
                // signal stayed ignored in the child.
                #[cfg(target_os = "linux")]
                {
                    libc::signal(libc::SIGRTMIN() + 2, libc::SIG_IGN);
                    let mut set: libc::sigset_t = std::mem::zeroed();
                    libc::sigemptyset(&mut set);
                    libc::sigaddset(&mut set, libc::SIGRTMIN() + 3);
                    assert_eq!(
                        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()),
                        0
                    );
                }
            }
            "block" => {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, libc::SIGTERM);
                libc::sigaddset(&mut set, libc::SIGPIPE);
                assert_eq!(
                    libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()),
                    0
                );
            }
            other => panic!("unknown helper mode {other}"),
        }
    }

    // Injected-EIO mode (B3-R, Linux): the spawn must fail
    // through the handshake with the actual error number, and the
    // command must never execute (its side-effect marker proves
    // it). The faulty implementation skipped the failed query, so
    // the command ran with SIGTERM still ignored.
    #[cfg(target_os = "linux")]
    if mode == "eio" {
        let marker = cwd.join("eio-command-ran");
        let command = format!("printf ran > {}", marker.display());
        let req = request(&command, &cwd, base_env());
        let (result, _out) = capture(&req, ExecControl::new());
        match &result.outcome {
            ExecOutcome::SpawnFailed(reason) => {
                assert!(
                    reason.contains("signal state setup"),
                    "failure must come through the stage-7 handshake: {reason}"
                );
                assert!(
                    reason.contains("errno 5"),
                    "handshake must carry the actual error number (EIO = 5): {reason}"
                );
            }
            other => panic!(
                "injected EIO on the SIGTERM query must be SpawnFailed, got {other:?}"
            ),
        }
        assert!(
            !marker.exists(),
            "command must never execute after a proven signal setup failure"
        );
        // Parent state preserved: SIGTERM is still ignored here.
        // (`signal` returns the previous handler and is not the
        // interposed query path.)
        let prev = unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
        assert_eq!(prev, libc::SIG_IGN, "parent SIGTERM disposition changed");
        return;
    }

    // Realtime mode has its own child/parent assertions (Linux).
    #[cfg(target_os = "linux")]
    if mode == "rt" {
        let req = request(
            "grep -E '^(SigBlk|SigIgn):' /proc/self/status",
            &cwd,
            base_env(),
        );
        let (result, out) = capture(&req, ExecControl::new());
        assert_eq!(result.outcome, ExecOutcome::Exited(0), "rt mode");
        let text = String::from_utf8_lossy(&out).into_owned();
        let field = |name: &str| -> u64 {
            let line = text
                .lines()
                .find(|l| l.starts_with(name))
                .unwrap_or_else(|| panic!("missing {name} in:\n{text}"));
            u64::from_str_radix(line.split_whitespace().nth(1).unwrap(), 16).unwrap()
        };
        let rt_ign = libc::SIGRTMIN() + 2;
        let rt_blk = libc::SIGRTMIN() + 3;
        assert_eq!(
            field("SigIgn:") & (1u64 << (rt_ign as u64 - 1)),
            0,
            "realtime signal {rt_ign} must not stay ignored in child:\n{text}"
        );
        assert_eq!(
            field("SigBlk:") & (1u64 << (rt_blk as u64 - 1)),
            0,
            "realtime signal {rt_blk} must not stay blocked in child:\n{text}"
        );
        assert_eq!(field("SigBlk:"), 0, "child mask must be empty (rt mode):\n{text}");
        // Parent state preserved: RT+2 still ignored, RT+3 still blocked.
        unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            assert_eq!(libc::sigaction(rt_ign, std::ptr::null(), &mut old), 0);
            assert_eq!(old.sa_sigaction, libc::SIG_IGN, "parent RT disposition changed");
            let mut current: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut current);
            assert_eq!(
                libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut current),
                0
            );
            assert_eq!(libc::sigismember(&current, rt_blk), 1, "parent RT mask changed");
        }
        return;
    }

    // The child must observe sanitised state regardless of the
    // parent's mask/dispositions set above.
    #[cfg(target_os = "linux")]
    {
        let req = request(
            "grep -E '^(SigBlk|SigIgn):' /proc/self/status",
            &cwd,
            base_env(),
        );
        let (result, out) = capture(&req, ExecControl::new());
        assert_eq!(result.outcome, ExecOutcome::Exited(0), "mode {mode}");
        let text = String::from_utf8_lossy(&out).into_owned();
        let field = |name: &str| -> u64 {
            let line = text
                .lines()
                .find(|l| l.starts_with(name))
                .unwrap_or_else(|| panic!("missing {name} in:\n{text}"));
            u64::from_str_radix(line.split_whitespace().nth(1).unwrap(), 16).unwrap()
        };
        assert_eq!(field("SigBlk:"), 0, "child signal mask must be empty (mode {mode}):\n{text}");
        let ign = field("SigIgn:");
        assert_eq!(ign & (1u64 << (libc::SIGTERM as u64 - 1)), 0, "SIGTERM must not be ignored in child:\n{text}");
        assert_eq!(ign & (1u64 << (libc::SIGPIPE as u64 - 1)), 0, "SIGPIPE must not be ignored in child:\n{text}");
    }

    // Behavioural, portable: a SIGTERM the parent ignores/blocks
    // must terminate the child shell (default disposition, empty
    // mask), not be swallowed.
    let req = request("kill -TERM $$; printf survived", &cwd, base_env());
    let (result, out) = capture(&req, ExecControl::new());
    assert_eq!(
        result.outcome,
        ExecOutcome::Signalled(libc::SIGTERM),
        "mode {mode}: child must die on SIGTERM, out: {}",
        String::from_utf8_lossy(&out)
    );

    // Parent state is preserved after the executions.
    unsafe {
        match mode.as_str() {
            "ignore" => {
                let mut old: libc::sigaction = std::mem::zeroed();
                assert_eq!(libc::sigaction(libc::SIGTERM, std::ptr::null(), &mut old), 0);
                assert_eq!(old.sa_sigaction, libc::SIG_IGN, "parent SIGTERM disposition changed");
            }
            "block" => {
                let mut current: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut current);
                assert_eq!(
                    libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut current),
                    0
                );
                assert_eq!(libc::sigismember(&current, libc::SIGTERM), 1, "parent mask changed");
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn child_signal_state_is_sanitised_and_parent_state_preserved() {
    // Guard against recursive re-invocation.
    if std::env::var_os("GEV_SE2A2_SIGNAL_HELPER").is_some() {
        return;
    }
    let exe = std::env::current_exe().expect("test binary path");
    let mut modes = vec!["ignore", "block"];
    #[cfg(target_os = "linux")]
    modes.push("rt");
    for mode in modes {
        let output = std::process::Command::new(&exe)
            .args([
                "--exact",
                "signal_helper_parent",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("GEV_SE2A2_SIGNAL_HELPER", mode)
            .output()
            .expect("helper parent spawns");
        assert!(
            output.status.success(),
            "signal helper (mode {mode}) failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// B3-R: Hana's injected EIO on the SIGTERM disposition query.
/// Only the recognised reserved-signal failures (Linux/glibc
/// 32/33 with EINVAL — exercised implicitly by every successful
/// spawn, whose sanitisation loop queries them) may be skipped;
/// an unexpected EIO on SIGTERM must fail the spawn through the
/// stage-7 handshake with errno 5, and the command must not run.
/// Reproduced via the LD_PRELOAD interposition library above —
/// no production-code seam.
#[cfg(target_os = "linux")]
#[test]
fn signal_query_unexpected_failure_fails_spawn_via_handshake() {
    if std::env::var_os("GEV_SE2A2_SIGNAL_HELPER").is_some() {
        return;
    }
    let dir = gev_ai::temp::TestDir::new("se2a2-b3r-eio");
    let so = compile_interpose_lib(dir.path());
    let exe = std::env::current_exe().expect("test binary path");
    let output = std::process::Command::new(&exe)
        .args([
            "--exact",
            "signal_helper_parent",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GEV_SE2A2_SIGNAL_HELPER", "eio")
        .env(
            "GEV_SE2A2_INJECT_SIGACTION",
            format!("{}:{}", libc::SIGTERM, libc::EIO),
        )
        .env("LD_PRELOAD", &so)
        .output()
        .expect("eio helper spawns");
    assert!(
        output.status.success(),
        "eio signal helper failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

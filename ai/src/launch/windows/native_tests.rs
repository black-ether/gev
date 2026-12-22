use super::tests::helper_exe;
use super::*;
use crate::launch::{Console, Stdio};
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio as StdStdio};

fn spec(args: &[&str]) -> LaunchSpec {
    LaunchSpec {
        program: helper_exe().into(),
        args: args.iter().map(OsString::from).collect(),
        env: Environment::Inherit,
        cwd: None,
        stdin: Stdio::Null,
        stdout: Stdio::Pipe,
        stderr: Stdio::Pipe,
        console: Console::Parent,
    }
}

fn report(request: LaunchSpec) -> super::tests::HelperReport {
    let output = launch(request).unwrap().wait_with_output().unwrap();
    assert!(output.status.success(), "{:?}", output.status);
    super::tests::parse_helper_output(&output.stdout)
}

#[test]
fn native_argv_and_inherited_environment_match_command() {
    use std::os::windows::ffi::OsStringExt;
    let mut request = spec(&[
        "",
        "a b",
        "世界 😀",
        "one\ttwo",
        r#"a\"b"#,
        "ends in \\",
        "x\\\\",
        "\"",
    ]);
    request
        .args
        .push(OsString::from_wide(&[0xd800, 0x41, 0xdc00]));
    request.args.push("x".repeat(32000).into());
    let reference = super::tests::run_standard_helper(&request.args, None);
    let actual = report(request);
    assert!(actual.args == reference.args);
    // Avoid printing ambient credentials on a mismatch.
    assert!(actual.env == reference.env);
}

fn compare_environment(entries: Vec<(OsString, OsString)>) {
    let reference = super::tests::run_standard_helper(&[], Some(&entries));
    assert_eq!(reference.env.len(), entries.len());
    for pair in &entries {
        assert!(reference.env.contains(pair));
    }
    let mut request = spec(&[]);
    request.env = Environment::Replace(entries);
    let actual = report(request);
    assert!(actual.env == reference.env);
}

#[test]
fn native_cleared_and_replacement_environments_match_command() {
    compare_environment(vec![]);
    compare_environment(vec![
        ("z".into(), "a=b".into()),
        ("世界".into(), "😀".into()),
        ("A".into(), "".into()),
    ]);
}

#[test]
fn native_environment_preserves_unpaired_units() {
    use std::os::windows::ffi::OsStringExt;
    compare_environment(vec![
        (OsString::from_wide(&[0xd800]), "key".into()),
        ("K".into(), OsString::from_wide(&[0x41, 0xdc00])),
    ]);
}

#[test]
fn native_unicode_environment_exceeds_command_line_ceiling() {
    compare_environment(vec![
        ("A".into(), "v".repeat(20000).into()),
        ("B".into(), "w".repeat(20000).into()),
    ]);
}

#[test]
fn selected_program_beats_path_and_extension_decoys_and_keeps_lexical_argv_zero() {
    let dir = helper_exe().parent().unwrap();
    let other = dir.join("other");
    fs::create_dir(&other).unwrap();
    let selected = dir.join("rrg");
    fs::copy(helper_exe(), &selected).unwrap();
    for decoy in [
        other.join("rrg"),
        other.join("rrg.exe"),
        dir.join("rrg.exe"),
    ] {
        fs::write(decoy, "wrong image").unwrap();
    }
    let mut request = spec(&[]);
    request.program = other.join(r"..\rrg");
    request.cwd = Some(other.clone());
    request.env = Environment::Replace(vec![
        ("PATH".into(), other.into()),
        ("PATHEXT".into(), ".EXE".into()),
    ]);
    assert_eq!(report(request.clone()).args, [request.program.as_os_str()]);
    request.program = dir.join("absent");
    fs::copy(helper_exe(), request.program.with_extension("exe")).unwrap();
    assert_eq!(launch(request).err().unwrap().raw_os_error(), Some(2));
}

#[test]
fn native_working_directory_matches_command() {
    for path in [
        None,
        Some("src".into()),
        Some(helper_exe().parent().unwrap().to_owned()),
        Some(fs::canonicalize(helper_exe().parent().unwrap()).unwrap()),
    ] {
        let mut request = spec(&["--cwd"]);
        let mut reference = Command::new(helper_exe());
        if let Some(dir) = &path {
            reference.current_dir(dir);
        }
        request.cwd = path.clone();
        let expected = reference.arg("--cwd").output().unwrap();
        assert!(expected.status.success());
        let actual = launch(request).unwrap().wait_with_output().unwrap();
        assert!(actual.status.success());
        assert_eq!(
            super::tests::hex_to_os(std::str::from_utf8(&actual.stdout).unwrap()),
            super::tests::hex_to_os(std::str::from_utf8(&expected.stdout).unwrap()),
            "{path:?}"
        );
    }
}

#[test]
fn only_untaken_stream_is_captured_and_parent_handles_do_not_inherit() {
    use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};
    for take_stdout in [true, false] {
        let marker = helper_exe().with_file_name("one-reader");
        let mut child = launch(spec(&["--streams", marker.to_str().unwrap()])).unwrap();
        for handle in [
            child.process.as_raw_handle(),
            child.stdout.as_ref().unwrap().0.as_raw_handle(),
            child.stderr.as_ref().unwrap().0.as_raw_handle(),
        ] {
            let mut flags = 0;
            assert_ne!(unsafe { GetHandleInformation(handle, &mut flags) }, 0);
            assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
        }
        // Each stream fits in one pipe buffer. Leave the taken reader
        // untouched until wait_with_output returns.
        let mut taken: Box<dyn Read> = if take_stdout {
            Box::new(child.take_stdout().unwrap())
        } else {
            Box::new(child.take_stderr().unwrap())
        };
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let mut bytes = Vec::new();
        taken.read_to_end(&mut bytes).unwrap();
        if take_stdout {
            assert_eq!(bytes, b"out:");
            assert!(output.stdout.is_empty());
            assert_eq!(output.stderr, b"err:");
        } else {
            assert_eq!(bytes, b"err:");
            assert!(output.stderr.is_empty());
            assert_eq!(output.stdout, b"out:");
        }
    }
}

#[test]
fn drains_both_streams_beyond_pipe_capacity() {
    let mut request = spec(&["--fill"]);
    request.console = Console::Hidden;
    let output = launch(request).unwrap().wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, vec![b'o'; 262144]);
    assert_eq!(output.stderr, vec![b'e'; 262144]);
}

#[test]
fn waits_on_process_signal_and_preserves_exit_bits() {
    for code in [0, 17, 259, 0x81234567u32 as i32] {
        let mut child = launch(spec(&["--exit", &code.to_string()])).unwrap();
        assert_ne!(child.id(), 0);
        assert_eq!(child.wait().unwrap().code(), Some(code));
        assert_eq!(child.try_wait().unwrap().unwrap().code(), Some(code));
        child.kill().unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(code));
    }
    let mut child = launch(spec(&["--sleep"])).unwrap();
    assert!(child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(1));
}

#[test]
fn taken_readers_outlive_child_and_drop_does_not_terminate() {
    let marker = helper_exe().with_file_name("drop");
    let mut child = launch(spec(&["--streams", marker.to_str().unwrap()])).unwrap();
    let mut stdout = child.take_stdout().unwrap();
    let mut stderr = child.take_stderr().unwrap();
    assert!(child.take_stdout().is_none() && child.take_stderr().is_none());
    drop(child);
    let mut bytes = Vec::new();
    stdout.read_to_end(&mut bytes).unwrap();
    stderr.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"out:err:");
    assert_eq!(fs::read_to_string(marker).unwrap(), "[2, 3, 3]");
}

#[test]
fn null_and_pipe_endpoints_have_native_types_and_stdin_eof() {
    for (tag, policy, expected) in [
        ("null", Stdio::Null, "[2, 2, 2]"),
        ("pipe", Stdio::Pipe, "[3, 3, 3]"),
    ] {
        let marker = helper_exe().with_file_name(tag);
        let mut request = spec(&["--streams", marker.to_str().unwrap()]);
        request.stdin = policy;
        request.stdout = policy;
        request.stderr = policy;
        let mut child = launch(request).unwrap();
        if policy == Stdio::Null {
            assert!(child.take_stdout().is_none() && child.take_stderr().is_none());
        }
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(fs::read_to_string(marker).unwrap(), expected);
        if policy == Stdio::Pipe {
            assert_eq!(output.stdout, b"out:");
            assert_eq!(output.stderr, b"err:");
        } else {
            assert!(output.stdout.is_empty() && output.stderr.is_empty());
        }
    }
}

#[test]
fn inherits_redirected_parent_streams() {
    const NAME: &str = "launch::windows::native_tests::inherits_redirected_parent_streams";
    if let Some(path) = std::env::var_os("GEV_H1B_INHERIT_HELPER") {
        let mut request = LaunchSpec {
            program: path.into(),
            args: vec!["--streams".into()],
            env: Environment::Inherit,
            cwd: None,
            console: Console::Parent,
            stdin: Stdio::Inherit,
            stdout: Stdio::Inherit,
            stderr: Stdio::Inherit,
        };
        request
            .args
            .push(request.program.with_file_name("inherited").into());
        assert!(launch(request).unwrap().wait().unwrap().success());
        return;
    }
    let mut parent = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture"])
        .env("GEV_H1B_INHERIT_HELPER", helper_exe())
        .stdin(StdStdio::piped())
        .stdout(StdStdio::piped())
        .stderr(StdStdio::piped())
        .spawn()
        .unwrap();
    parent.stdin.take().unwrap().write_all(b"hello").unwrap();
    let output = parent.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("out:hello"));
    assert!(String::from_utf8_lossy(&output.stderr).contains("err:hello"));
    assert_eq!(
        fs::read_to_string(helper_exe().with_file_name("inherited")).unwrap(),
        "[3, 3, 3]"
    );
}

#[test]
fn creation_and_preparation_errors() {
    let mut request = spec(&[]);
    request.cwd = Some("bad\0cwd".into());
    assert_eq!(
        launch(request).err().unwrap().kind(),
        io::ErrorKind::InvalidInput
    );
    let mut request = spec(&[]);
    request.program = request.program.with_file_name("missing.exe");
    let reference = Command::new(&request.program).spawn().unwrap_err();
    assert_eq!(
        launch_observed(request, |handles| {
            assert_eq!(handles.len(), 3);
            Ok(())
        })
        .err()
        .unwrap()
        .raw_os_error(),
        reference.raw_os_error()
    );
}

#[test]
fn native_environment_preserves_windows_special_entry_in_child() {
    let mut request = spec(&[]);
    request.env = Environment::Replace(vec![
        (OsString::from("=C:"), OsString::from(r"C:\Users\special")),
        (OsString::from("GEV_SPECIAL_TEST"), OsString::from("kept")),
    ]);
    let report = report(request);
    assert!(report.env.contains(&(
        OsString::from("=C:"),
        OsString::from(r"C:\Users\special")
    )));
    assert!(report.env.contains(&(
        OsString::from("GEV_SPECIAL_TEST"),
        OsString::from("kept")
    )));
}

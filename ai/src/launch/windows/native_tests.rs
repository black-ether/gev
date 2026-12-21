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

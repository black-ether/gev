//! A8a.1 — binary-level tests for the lightweight
//! `gev` executable: the real binary, driven
//! against a temp config home and a local stub
//! provider, in the state_cli / A6h host-proof
//! fixture shape.
//!
//! The stub follows the standing blocking-socket
//! discipline (docs/archive/checkpoints/A7B-WINDOWS-FAILURE-RECORD.md): a
//! BLOCKING listener and blocking reads, exactly
//! as in the ai_client / ai_session / ai_stored /
//! ai_host_proof fixtures, and a connection that
//! dies before a complete request is read is
//! COUNTED, never silently swallowed.

use gev_ai::client::{AuthMethod, CredentialEnvelope, Provider};
use gev_ai::gevcard::{PlaintextConsent, SetupOutcome};
use gev_ai::manage::{AddDefinition, RemoveDefinition, SelectOutcome, SelectionHalf};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ---- Stub server (blocking discipline) -----------

fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Stub {
    base_url: String,
    addr: std::net::SocketAddr,
    heads: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<String>>>,
    dropped: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn sse_reply(text: &str) -> String {
    let body = format!(
        "data: {}\n\ndata: {{\"choices\": [], \"usage\": {{\"prompt_tokens\": 42, \"completion_tokens\": 6}}}}\n\ndata: [DONE]\n\n",
        serde_json::json!({"choices": [{"delta": {"content": text}}]})
    );
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn sse_raw_response(events: &[String]) -> String {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(event);
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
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
    chat_response: &mut impl FnMut() -> String,
    seen_heads: &Mutex<Vec<String>>,
    seen_bodies: &Mutex<Vec<String>>,
    before_response: &mut impl FnMut(),
) -> bool {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut body_at = None;
    while body_at.is_none() {
        match stream.read(&mut chunk) {
            // A background context-window probe may be cancelled by process
            // exit before sending a complete request; it is not a dropped
            // provider connection.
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
    lock_unpoisoned(seen_bodies)
        .push(String::from_utf8_lossy(&buf[body_at..body_at + len]).into_owned());
    before_response();
    let chat_response = chat_response();
    stream.write_all(chat_response.as_bytes()).is_ok() && stream.flush().is_ok()
}

fn start_stub(reply_text: &str) -> Stub {
    start_gated_stub(reply_text, || {})
}

fn start_gated_stub(reply_text: &str, before_response: impl FnMut() + Send + 'static) -> Stub {
    let response = sse_reply(reply_text);
    start_stub_with_response(move || response.clone(), before_response)
}

fn start_stub_with_response(
    mut response: impl FnMut() -> String + Send + 'static,
    mut before_response: impl FnMut() + Send + 'static,
) -> Stub {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let dropped = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let seen_heads = heads.clone();
    let seen_bodies = bodies.clone();
    let dropped_count = dropped.clone();
    let stop_flag = stop.clone();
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
            if !serve_connection(&mut stream, &mut response, &seen_heads, &seen_bodies, &mut before_response) {
                dropped_count.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    Stub {
        base_url: format!("http://{addr}/v1"),
        addr,
        heads,
        bodies,
        dropped,
        stop,
        handle: Some(handle),
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn shell_stub(replies: Vec<String>) -> Stub {
    let mut replies = replies.into_iter();
    start_stub_with_response(
        move || replies.next().unwrap_or_else(|| sse_reply("unexpected extra request")),
        || {},
    )
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn shell_home(stub: &Stub) -> TempHome {
    let home = TempHome::new("production-shell");
    std::fs::write(home.ai(), format!(
        "log_dir = \"\"\n[[providers]]\nname = \"C2 Fixture\"\nbase_url = {:?}\nmodel = \"fixture-model\"\nauth = \"none\"\n",
        stub.base_url,
    )).unwrap();
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir(&profiles).unwrap();
    std::fs::write(
        profiles.join("shell.toml"),
        "provider = \"C2 Fixture\"\n[capabilities]\nshell = true\n",
    ).unwrap();
    home
}

fn agent_home(tag: &str, stub: &Stub) -> TempHome {
    let home = TempHome::new(tag);
    std::fs::write(
        home.ai(),
        format!(
            "[[providers]]\nname = \"C2 Fixture\"\nbase_url = {:?}\nmodel = \"fixture-model\"\nauth = \"none\"\n",
            stub.base_url,
        ),
    )
    .unwrap();
    home
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn shell_command(home: &TempHome, args: &[&str], extra_env: &[(&str, &std::path::Path)]) -> Command {
    let cmd = home.command(args, extra_env);
    #[cfg(windows)]
    let cmd = {
        // The test runner can inherit additional Win32 pseudo-entries.
        // Supply ordinary inputs to the positive native fixture.
        let mut cmd = cmd;
        let overrides: Vec<_> = cmd.get_envs().map(|(k, v)| (k.to_owned(), v.map(ToOwned::to_owned))).collect();
        cmd.env_clear().envs(std::env::vars_os().filter(|(k, _)| !k.to_string_lossy().starts_with('=')));
        for (key, value) in overrides {
            if let Some(value) = value {
                cmd.env(key, value);
            } else {
                cmd.env_remove(key);
            }
        }
        cmd
    };
    cmd
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn shell_call(index: usize, id: &str, arguments: &str) -> serde_json::Value {
    serde_json::json!({
        "index": index, "id": id, "type": "function",
        "function": {"name": "shell", "arguments": arguments},
    })
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn native_shell_reply(calls: &[serde_json::Value]) -> String {
    sse_raw_response(&[serde_json::json!({"choices": [{
        "delta": {"tool_calls": calls, "content": "provisional tool commentary"},
        "finish_reason": "tool_calls",
    }]}).to_string()])
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn shell_proposal() -> String {
    native_shell_reply(&[shell_call(0, "call_fixture",
        r#"{"command":"echo ran >> execution-marker; echo c2-shell-output; exit 7"}"#,
    )])
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn edit_proposal(old: &str, new: &str) -> String {
    let arguments = serde_json::json!({
        "path": "edit-fixture.txt",
        "edits": [{"old": old, "new": new}],
    });
    let mut call = shell_call(0, "provider-edit-fixture", &arguments.to_string());
    call["function"]["name"] = "edit".into();
    native_shell_reply(&[call])
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn multi_file_edit_proposal() -> String {
    let arguments = serde_json::json!({"files":[
        {"path":"edit-fixture.txt", "edits":[{"old":"before","new":"after"}]},
        {"path":"other.txt", "edits":[{"old":"initial","new":"updated"}]},
    ]});
    let mut call = shell_call(0, "provider-edit-fixture", &arguments.to_string());
    call["function"]["name"] = "edit".into();
    native_shell_reply(&[call])
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn assert_multi_file_edit_log(dir: &std::path::Path) {
    use serde_json::Value;

    let rows: Vec<Value> = std::fs::read_to_string(dir.join("events.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let writes: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "edit_applied")
        .collect();
    assert_eq!(writes.len(), 2);
    for (index, (path, change)) in [
        ("edit-fixture.txt", "-before\n"),
        ("other.txt", "-initial\n"),
    ]
    .into_iter()
    .enumerate()
    {
        let row = writes[index];
        assert_eq!(row["write_ordinal"], index + 1);
        assert_eq!(row["file_index"], index + 1);
        assert_eq!(row["role"], "replace");
        assert_eq!(row["supplied_path"], path);
        assert_eq!(row["invocation_id"], writes[0]["invocation_id"]);
        assert_eq!(row["diff_status"], "stored");
        let diff = std::fs::read_to_string(dir.join(row["payload"].as_str().unwrap())).unwrap();
        assert!(diff.contains(change), "{diff}");
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_multi_file_edit_one_shot_with_and_without_shell() {
    use serde_json::Value;

    for flags in [&["--log"][..], &["--log", "--no-shell"][..]] {
        let stub = shell_stub(vec![multi_file_edit_proposal(), sse_reply(REPLY)]);
        let home = shell_home(&stub);
        let work = home.root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("edit-fixture.txt"), "before").unwrap();
        std::fs::write(work.join("other.txt"), "initial").unwrap();
        let logs = home.root.join("logs");
        let env = [("GEV_AI_LOG_DIR", logs.as_path())];
        let args: Vec<_> = flags.iter().copied().chain(["edit both"]).collect();
        let output = shell_command(&home, &args, &env)
            .stdin(std::process::Stdio::null()).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(
            std::fs::read_to_string(work.join("edit-fixture.txt")).unwrap(),
            "after"
        );
        assert_eq!(
            std::fs::read_to_string(work.join("other.txt")).unwrap(),
            "updated"
        );
        let bodies = stub.bodies();
        let first: Value = serde_json::from_str(&bodies[0]).unwrap();
        let tools = first["tools"].as_array().unwrap();
        assert_eq!(
            tools.iter().any(|tool| tool["function"]["name"] == "shell"),
            flags.len() == 1
        );
        let edit = tools
            .iter()
            .find(|tool| tool["function"]["name"] == "edit")
            .unwrap();
        let files = &edit["function"]["parameters"]["properties"]["files"];
        assert_eq!(files["minItems"], 1);
        assert_eq!(files["maxItems"], 8);
        assert_eq!(files["items"]["additionalProperties"], false);
        assert!(edit["function"]["description"]
            .as_str()
            .unwrap()
            .contains("earlier writes remain"));
        let follow: Value = serde_json::from_str(&bodies[1]).unwrap();
        let message = follow["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["tool_call_id"] == "provider-edit-fixture")
            .unwrap();
        let result: Value = serde_json::from_str(message["content"].as_str().unwrap()).unwrap();
        assert_eq!(result["files"][0]["status"], "committed");
        assert_eq!(result["files"][1]["status"], "committed");
        assert_multi_file_edit_log(&session_dirs(&logs)[0]);
        assert_eq!(stub.dropped(), 0);
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn create_call(index: usize, id: &str, path: &str, content: &str) -> serde_json::Value {
    let args = serde_json::json!({"op":"create","path":path,"content":content});
    let mut call = shell_call(index, id, &args.to_string());
    call["function"]["name"] = "edit".into();
    call
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn assert_create_sidecar(dir: &std::path::Path, path: &str, contents: &[u8], diff: &str) {
    let rows = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let writes: Vec<serde_json::Value> = rows
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|row| row["kind"] == "edit_applied" && row["supplied_path"] == path)
        .collect();
    assert_eq!(writes.len(), 1);
    let write = &writes[0];
    assert_eq!(write["role"], "create");
    assert_eq!(write["before_exists"], false);
    assert!(write["before_sha256"].is_null());
    assert_eq!(write["after_sha256"], gev_ai::ailog::sha256_hex(contents));
    assert_eq!(write["diff_status"], "stored");
    let payload = dir.join(write["payload"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(payload).unwrap(), diff);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_native_create_with_shell_disabled_records_empty_and_nonempty_files() {
    use serde_json::Value;

    let content = "\u{feff}λ\r\nlast";
    let stub = shell_stub(vec![
        native_shell_reply(&[
            create_call(0, "empty", "empty.txt", ""),
            create_call(1, "create", "text.txt", content),
            create_call(2, "collision", "text.txt", "losing content"),
        ]),
        sse_reply(REPLY),
    ]);
    let home = shell_home(&stub);
    let work = home.root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let logs = home.root.join("logs");
    let env = [("GEV_AI_LOG_DIR", logs.as_path())];
    let output = shell_command(
        &home,
        &["--log", "--no-shell", "Create the fixture files"],
        &env,
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(
        std::fs::read(work.join("text.txt")).unwrap(),
        content.as_bytes()
    );
    assert!(std::fs::read(work.join("empty.txt")).unwrap().is_empty());

    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    let first: Value = serde_json::from_str(&bodies[0]).unwrap();
    let tools = first["tools"].as_array().unwrap();
    assert!(!tools.iter().any(|tool| tool["function"]["name"] == "shell"));
    let edit = tools
        .iter()
        .find(|tool| tool["function"]["name"] == "edit")
        .unwrap();
    assert_eq!(
        edit["function"]["parameters"]["properties"]["content"]["type"],
        "string"
    );
    assert!(edit["function"]["description"]
        .as_str()
        .unwrap()
        .contains(r#"{"op":"create","path":"new.txt","content":"hello\n"}"#));
    let follow: Value = serde_json::from_str(&bodies[1]).unwrap();
    let result = |id: &str| -> Value {
        let message = follow["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["tool_call_id"] == id)
            .unwrap();
        serde_json::from_str(message["content"].as_str().unwrap()).unwrap()
    };
    assert_eq!(
        result("empty")["files"][0],
        serde_json::json!({
            "index":1, "path":"empty.txt", "status":"committed","bytes":0
        })
    );
    assert_eq!(result("create")["files"][0]["bytes"], content.len());
    assert_eq!(result("collision")["status"], "refused");
    assert_eq!(
        result("collision")["files"][0]["reason"],
        "destination_exists"
    );
    let dir = &session_dirs(&logs)[0];
    assert_create_sidecar(dir, "empty.txt", b"", "--- /dev/null\n+++ empty.txt\n");
    assert_create_sidecar(dir, "text.txt", content.as_bytes(),
        "--- /dev/null\n+++ text.txt\n@@ -0,0 +1,2 @@\n+\u{feff}λ\n+last\n\\ No newline at end of file\n");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn assert_edit_sidecar(dir: &std::path::Path, before: &[u8], after: &[u8]) {
    let text = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let rows: Vec<serde_json::Value> = text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert!(!rows.iter().any(|row| row["kind"] == "file_changes"));
    let edits: Vec<_> = rows.iter().filter(|row| row["kind"] == "edit_applied").collect();
    assert_eq!(edits.len(), 1);
    let edit = edits[0];
    assert_eq!(edit["diff_status"], "stored");
    assert_eq!(edit["before_sha256"], gev_ai::ailog::sha256_hex(before));
    assert_eq!(edit["after_sha256"], gev_ai::ailog::sha256_hex(after));
    let diff = std::fs::read_to_string(dir.join(edit["payload"].as_str().unwrap())).unwrap();
    let old = std::str::from_utf8(before).unwrap().trim_end_matches(['\r', '\n']);
    let new = std::str::from_utf8(after).unwrap().trim_end_matches(['\r', '\n']);
    assert!(diff.contains(&format!("\n-{old}\n")) && diff.contains(&format!("\n+{new}\n")));
    assert!(
        diff.starts_with("--- edit-fixture.txt\n+++ edit-fixture.txt\n@@"),
        "{diff}"
    );
    assert!(!diff.contains('\r'));
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_native_edit_works_with_default_flags_and_both_shell_opt_outs() {
    for (flags, shell, recording) in [
        (&[][..], true, true),
        (&["--no-log"][..], true, false),
        (&["--no-shell"][..], false, true),
        (&["--log", "--no-shell"][..], false, true),
        (&["--profile", "shell-off"][..], false, true),
        (&["--profile", "shell-unrecorded"][..], true, false),
        (&["--log", "--profile", "shell-unrecorded"][..], true, true),
    ] {
        let stub = shell_stub(vec![edit_proposal("before\n", "after\n"), sse_reply(REPLY)]);
        let home = shell_home(&stub);
        std::fs::write(
            home.ai().parent().unwrap().join("profiles/shell-off.toml"),
            "provider = \"C2 Fixture\"\n[capabilities]\nshell = false\n",
        )
        .unwrap();
        std::fs::write(
            home.ai().parent().unwrap().join("profiles/shell-unrecorded.toml"),
            "provider = \"C2 Fixture\"\nrecording = \"off\"\n[capabilities]\nshell = true\n",
        ).unwrap();
        let logs = home.root.join("direct-edit-logs");
        let file = home.root.join("work/edit-fixture.txt");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"before\r\n").unwrap();
        let mut args = flags.to_vec();
        args.push("question");
        let output = shell_command(&home, &args, &[("GEV_AI_LOG_DIR", logs.as_path())])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(stdout(&output), format!("{REPLY}\n"));
        assert_eq!(std::fs::read(file).unwrap(), b"after\r\n");
        let bodies = stub.bodies();
        assert_eq!(bodies.len(), 2);
        let initial: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
        let follow: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
        let tools = initial["tools"].as_array().unwrap();
        assert_eq!(initial["tools"], follow["tools"]);
        assert_eq!(
            tools.iter().any(|tool| tool["function"]["name"] == "shell"),
            shell
        );
        let edit = tools
            .iter()
            .find(|tool| tool["function"]["name"] == "edit")
            .unwrap();
        let description = edit["function"]["description"].as_str().unwrap();
        assert!(description.contains(
            "check that it is the code you meant before copying old from it; otherwise reread the relevant lines"
        ));
        assert!(description.contains("Use move only within one file."));
        assert!(description.contains("Copy can use the same file or a different existing file."));
        assert!(description.contains("call copy and wait for success, then call delete on the original source range with its original fingerprint"));
        assert!(description.contains("verify it before deleting"));
        assert!(description.contains("without repeating the successful copy"));
        assert!(edit["function"]["description"].as_str().unwrap().contains(
            r#"{"path":"file.py","edits":[{"old":"A","new":"B"}]}"#,
        ));
        let parameters = &edit["function"]["parameters"];
        assert!(parameters.get("required").is_none());
        assert_eq!(
            parameters["properties"]["op"]["enum"],
            serde_json::json!(["replace", "inspect", "move", "copy", "delete", "replace_range", "create"]),
        );
        assert_eq!(parameters["additionalProperties"], false);
        assert_eq!(parameters["properties"]["edits"]["minItems"], 1);
        assert_eq!(parameters["properties"]["edits"]["maxItems"], 32);
        assert_eq!(
            parameters["properties"]["edits"]["items"]["required"],
            serde_json::json!(["old", "new"])
        );
        assert_eq!(
            parameters["properties"]["edits"]["items"]["additionalProperties"],
            false
        );
        let messages = follow["messages"].as_array().unwrap();
        let assistant = messages
            .iter()
            .find(|m| m.get("tool_calls").is_some())
            .unwrap();
        assert_eq!(assistant["tool_calls"][0]["id"], "provider-edit-fixture");
        let result = messages.iter().find(|m| m["role"] == "tool").unwrap();
        assert_eq!(result["tool_call_id"], "provider-edit-fixture");
        assert!(result["content"]
            .as_str()
            .unwrap()
            .contains("Edited edit-fixture.txt: 1 replacement (line 1)."));
        assert!(!result["content"].as_str().unwrap().contains("@@"));
        assert!(stderr(&output).contains("Direct edit"));
        let dirs = session_dirs(&logs);
        assert_eq!(dirs.len(), usize::from(recording), "{flags:?}: {}", stderr(&output));
        if let Some(dir) = dirs.first() {
            assert_edit_sidecar(dir, b"before\r\n", b"after\r\n");
        }
        assert_eq!(stub.dropped(), 0);
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_guarded_range_edits_record_proof_and_one_diff_per_mutation() {
    use serde_json::{json, Value};

    fn edit(index: usize, id: &str, arguments: Value) -> Value {
        let mut call = shell_call(index, id, &arguments.to_string());
        call["function"]["name"] = "edit".into();
        call
    }

    let bytes = b"A\r\nB\n";
    let proof = format!("rf1.2.{}", &gev_ai::ailog::sha256_hex(bytes)[..32]);
    let source = |start, end| json!({"path":"range.txt", "start":start, "end":end, "fingerprint":proof});
    let boundary = |first, last| json!({
        "op":"inspect", "source":{"path":"range.txt","start":2,"end":3,"first":first,"last":last}
    });
    let unmatched = |start, end| json!({
        "op":"delete", "source":{"path":"range.txt", "start":start, "end":end,
            "fingerprint":"rf1.2.00000000000000000000000000000000"}
    });
    let failure_cases = [
        ("content", unmatched(1, 2), "source_fingerprint_mismatch"),
        ("line-count", unmatched(1, 1), "range_line_count_mismatch"),
        ("out-of-bounds", unmatched(40, 41), "range_out_of_bounds"),
        ("schema", json!({"op":"delete","source":{"path":"range.txt","start":1,"end":1}}), "schema"),
        ("missing-file", json!({"op":"inspect","source":{
            "path":"missing.txt","start":1,"end":1,"first":"","last":""
        }}), "io"),
        ("invalid-utf8", json!({"op":"inspect","source":{
            "path":"invalid.txt","start":1,"end":1,"first":"","last":""
        }}), "invalid_utf8"),
        #[cfg(windows)]
        ("commit-io", json!({"op":"delete","source":{
            "path":"locked.txt","start":1,"end":2,"fingerprint":proof
        }}), "commit_io"),
    ];
    let head = format!("rf1.1.{}", &gev_ai::ailog::sha256_hex(b"head\r\n")[..32]);
    let mut mutation_batch = vec![
        edit(0, "move", json!({"op":"move", "source":source(2, 3),
            "destination":{"path":"range.txt", "before":1, "anchor":"head"}})),
        edit(1, "copy", json!({"op":"copy", "source":source(1, 2),
            "destination":{"path":"./range.txt", "before":4, "anchor":"end"}})),
        edit(2, "stale", json!({"op":"delete", "source":source(40, 41)})),
        edit(3, "shifted", json!({"op":"delete", "source":{
            "path":"range.txt","start":1,"end":1,"fingerprint":head
        }})),
    ];
    for (id, call, _) in &failure_cases {
        mutation_batch.push(edit(mutation_batch.len(), id, call.clone()));
    }
    let mut truncated = edit(mutation_batch.len(), "schema-truncated", Value::Null);
    truncated["function"]["arguments"] = json!(r#"{"op":"copy","source":"#);
    mutation_batch.push(truncated);
    let stub = shell_stub(vec![
        native_shell_reply(&[
            edit(0, "wrong-first", boundary("wrong", "B")),
            edit(1, "wrong-last", boundary("A", "wrong")),
            edit(2, "wrong-both", boundary("wrong", "wrong")),
            edit(3, "inspect", boundary("A", "B")),
        ]),
        native_shell_reply(&mutation_batch),
        sse_reply(REPLY),
    ]);
    let home = shell_home(&stub);
    let logs = home.root.join("range-edit-logs");
    let file = home.root.join("work/range.txt");
    let before = b"head\r\nA\r\nB\nend";
    let moved = b"A\r\nB\nhead\r\nend";
    let copied = b"A\r\nB\nhead\r\nA\r\nB\nend";
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, before).unwrap();
    std::fs::write(file.with_file_name("invalid.txt"), [0xff]).unwrap();
    #[cfg(windows)]
    let locked = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let path = file.with_file_name("locked.txt");
        std::fs::write(&path, bytes).unwrap();
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(path)
            .unwrap()
    };
    let output = shell_command(&home, &["--no-shell", "question"], &[("GEV_AI_LOG_DIR", logs.as_path())])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(std::fs::read(file).unwrap(), copied);
    #[cfg(windows)]
    {
        use std::io::Read;
        let mut contents = Vec::new();
        (&locked).read_to_end(&mut contents).unwrap();
        assert_eq!(contents, bytes);
    }
    assert_eq!(stub.dropped(), 0);
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 3);
    let follow: Value = serde_json::from_str(&bodies[2]).unwrap();
    let result = |id: &str| {
        follow["messages"].as_array().unwrap().iter()
            .find(|row| row["tool_call_id"] == id).unwrap()["content"].as_str().unwrap()
    };
    for (id, first, last) in [
        ("wrong-first", true, false), ("wrong-last", false, true), ("wrong-both", true, true),
    ] {
        let text = result(id);
        assert_eq!(text.contains("source.first"), first, "{text}");
        assert_eq!(text.contains("source.last"), last, "{text}");
        assert!(text.contains("Current text:") && text.contains("retry inspect") && !text.contains("rf1."), "{text}");
    }
    assert!(result("inspect").contains(&proof));
    assert!(result("inspect").contains("Check the preview before mutating"));
    assert!(result("move").contains("Result lines 1–2."));
    assert!(result("copy").contains("Result lines 4–5."));
    assert!(result("stale").contains("Several blocks match"));
    assert!(result("stale").contains("call inspect") && !result("stale").contains("rf1."));

    let dirs = session_dirs(&logs);
    assert_eq!(dirs.len(), 1);
    let rows: Vec<Value> = std::fs::read_to_string(dirs[0].join("events.jsonl")).unwrap()
        .lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert!(!rows.iter().any(|row| row["kind"] == "file_changes"));
    let native_result = |id: &str| rows.iter()
        .find(|row| row["kind"] == "native_result" && row["provider_call_id"] == id).unwrap();
    for id in ["wrong-first", "wrong-last", "wrong-both"] {
        let row = native_result(id);
        assert_eq!(row["status"], "refused");
        assert_eq!(row["range_edit"]["failure"], "inspect_boundary_mismatch");
        assert_eq!(row["range_edit"]["correction_offered"], false);
        assert!(!row.to_string().contains("rf1."));
    }
    let inspect = native_result("inspect");
    assert_eq!(inspect["status"], "succeeded");
    assert_eq!(inspect["range_edit"]["result"]["fingerprint"], proof);
    assert_eq!(inspect["range_edit"]["result"]["start"], 2);
    assert_eq!(inspect["range_edit"]["result"]["end"], 3);
    assert!(inspect["range_edit"].get("role").is_none());
    assert_eq!(inspect["range_edit"]["correction_offered"], false);
    let stale = native_result("stale");
    assert_eq!(stale["range_edit"]["failure"], "range_ambiguous");
    assert_eq!(stale["range_edit"]["correction_offered"], false);
    assert!(!stale.to_string().contains("rf1."));
    let shifted = native_result("shifted");
    assert_eq!(shifted["range_edit"]["failure"], "range_shifted");
    assert_eq!(shifted["range_edit"]["correction_offered"], true);
    for (id, _, expected) in &failure_cases {
        let row = native_result(id);
        assert_eq!(row["status"], "refused", "{id}: {row}");
        let range = &row["range_edit"];
        assert_eq!(range["failure"], *expected, "{id}: {row}");
        assert_eq!(range["correction_offered"], false, "{id}: {row}");
        assert!(range.get("role").is_none() && range.get("result").is_none(), "{id}: {row}");
    }
    for id in ["content", "line-count", "out-of-bounds"] {
        assert_eq!(native_result(id)["range_edit"]["source_search"], "range_no_match");
    }
    assert_eq!(native_result("schema")["range_edit"]["op"], "delete");
    let truncated = &native_result("schema-truncated")["range_edit"];
    assert_eq!(truncated["op"], "copy");
    assert_eq!(truncated["failure"], "schema");
    assert_eq!(truncated["correction_offered"], false);

    let direct: Vec<_> = rows.iter().filter(|row| row["kind"] == "edit_applied").collect();
    assert_eq!(direct.len(), 2);
    for (row, op, old, new, start, end) in [
        (direct[0], "move", before.as_slice(), moved.as_slice(), 1, 2),
        (direct[1], "copy", moved.as_slice(), copied.as_slice(), 4, 5),
    ] {
        assert_eq!(row["range_edit"]["op"], op);
        assert_eq!(row["range_edit"]["role"], "same_file");
        assert_eq!(row["range_edit"]["correction_offered"], false);
        assert_eq!(native_result(op)["range_edit"]["role"], "same_file");
        assert_eq!(row["invocation_id"], native_result(op)["invocation_id"]);
        assert_eq!(row["write_ordinal"], 1);
        assert_eq!(row["range_edit"]["result"]["start"], start);
        assert_eq!(row["range_edit"]["result"]["end"], end);
        assert_eq!(row["before_sha256"], gev_ai::ailog::sha256_hex(old));
        assert_eq!(row["after_sha256"], gev_ai::ailog::sha256_hex(new));
        assert_eq!(row["diff_status"], "stored");
        let diff = std::fs::read_to_string(dirs[0].join(row["payload"].as_str().unwrap())).unwrap();
        assert!(diff.contains("\n+A\n+B\n"), "{diff}");
        assert!(!diff.contains('\r'), "{diff}");
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_cross_file_relocation_records_independent_copy_and_delete_results() {
    use serde_json::{json, Value};
    use std::fs;
    use std::path::Path;
    use std::sync::OnceLock;

    const SOURCE: &[u8] = b"head\nA\r\nB";
    const DESTINATION: &[u8] = b"before\r\nafter\r\n";
    const COPIED: &[u8] = b"before\r\nA\r\nB\r\nafter\r\n";
    const CASES: [&str; 3] = ["relocated", "blocked", "stale"];

    fn file(case: &str, side: &str) -> String {
        format!("{case}-{side}.txt")
    }

    fn check_bytes(work: &Path, case: &str, source: &[u8], destination: &[u8]) {
        assert_eq!(fs::read(work.join(file(case, "source"))).unwrap(), source, "{case}");
        assert_eq!(fs::read(work.join(file(case, "destination"))).unwrap(), destination, "{case}");
    }

    fn edit(index: usize, id: &str, arguments: Value) -> Value {
        let mut call = shell_call(index, id, &arguments.to_string());
        call["function"]["name"] = "edit".into();
        call
    }

    let original = format!("rf1.2.{}", &gev_ai::ailog::sha256_hex(b"A\r\nB")[..32]);
    let copied = format!("rf1.2.{}", &gev_ai::ailog::sha256_hex(b"A\r\nB\r\n")[..32]);
    let source = |case| json!({
        "path":file(case, "source"), "start":2, "end":3, "fingerprint":original
    });
    let destination = |case| json!({
        "path":file(case, "destination"), "before":2, "anchor":"after"
    });
    let inspect_and_move = native_shell_reply(&[
        edit(0, "inspect-source", json!({
            "op":"inspect", "source":{"path":file("relocated", "source"), "start":2, "end":3, "first":"A", "last":"B"}
        })),
        edit(1, "move-cross-file", json!({
            "op":"move", "source":source("relocated"), "destination":destination("relocated")
        })),
    ]);
    let copies: Vec<_> = CASES.iter().enumerate().map(|(index, case)| {
        edit(index, &format!("copy-{case}"), json!({
            "op":"copy", "source":source(case), "destination":destination(case)
        }))
    }).collect();
    let deletes: Vec<_> = CASES.iter().enumerate().map(|(index, case)| {
        edit(index, &format!("delete-{case}"), json!({"op":"delete", "source":source(case)}))
    }).collect();
    let mut replies = [
        inspect_and_move, native_shell_reply(&copies), native_shell_reply(&deletes), sse_reply(REPLY),
    ].into_iter();
    let work = Arc::new(OnceLock::<PathBuf>::new());
    let stub_work = work.clone();
    let mut round = 0;
    let stub = start_stub_with_response(move || replies.next().expect("unexpected request"), move || {
        let work = stub_work.get().unwrap();
        match round {
            1 => check_bytes(work, "relocated", SOURCE, DESTINATION),
            2 => {
                for case in CASES {
                    check_bytes(work, case, SOURCE, COPIED);
                }
                let blocked = work.join(file("blocked", "source"));
                let mut permissions = fs::metadata(&blocked).unwrap().permissions();
                permissions.set_readonly(true);
                fs::set_permissions(blocked, permissions).unwrap();
                fs::write(work.join(file("stale", "source")), b"head\nA\r\nchanged").unwrap();
            }
            _ => {}
        }
        round += 1;
    });
    let home = shell_home(&stub);
    let logs = home.root.join("relocation-logs");
    let work_dir = home.root.join("work");
    fs::create_dir_all(&work_dir).unwrap();
    for case in CASES {
        fs::write(work_dir.join(file(case, "source")), SOURCE).unwrap();
        fs::write(work_dir.join(file(case, "destination")), DESTINATION).unwrap();
    }
    let blocked = work_dir.join(file("blocked", "source"));
    let original_permissions = fs::metadata(&blocked).unwrap().permissions();
    work.set(work_dir.clone()).unwrap();
    let output = shell_command(
        &home, &["--no-shell", "question"], &[("GEV_AI_LOG_DIR", logs.as_path())],
    ).stdin(std::process::Stdio::null()).output().unwrap();
    fs::set_permissions(blocked, original_permissions).unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(stub.dropped(), 0);
    check_bytes(&work_dir, "relocated", b"head\n", COPIED);
    check_bytes(&work_dir, "blocked", SOURCE, COPIED);
    check_bytes(&work_dir, "stale", b"head\nA\r\nchanged", COPIED);

    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 4);
    let follow: Value = serde_json::from_str(&bodies[3]).unwrap();
    let result = |id: &str| {
        follow["messages"].as_array().unwrap().iter().find(|row| row["tool_call_id"] == id)
            .unwrap()["content"].as_str().unwrap()
    };
    assert!(result("inspect-source").contains(&original));
    let refusal = result("move-cross-file");
    assert!(refusal.contains("Move works only within one file") && refusal.contains("Nothing written"));
    assert!(refusal.contains("call copy and wait for success") && refusal.contains("verify it before deleting"));
    let copy = result("copy-relocated");
    assert!(copy.contains(&format!("Destination fingerprint {copied}")));
    assert!(copy.contains("original source coordinates and fingerprint"));
    assert!(copy.contains("CRLF separator after") && !copy.contains(&original));
    assert!(result("delete-blocked").contains("read-only"));
    assert!(result("delete-stale").contains("Source fingerprint mismatch"));

    let dirs = session_dirs(&logs);
    assert_eq!(dirs.len(), 1);
    let rows: Vec<Value> = fs::read_to_string(dirs[0].join("events.jsonl")).unwrap()
        .lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let settled = |id: &str| rows.iter()
        .find(|row| row["kind"] == "native_result" && row["provider_call_id"] == id).unwrap();
    assert_eq!(settled("move-cross-file")["range_edit"]["failure"], "cross_file_move");
    assert_eq!(settled("delete-blocked")["status"], "refused");
    assert_eq!(settled("delete-stale")["range_edit"]["failure"], "source_fingerprint_mismatch");
    let direct: Vec<_> = rows.iter().filter(|row| row["kind"] == "edit_applied").collect();
    assert_eq!(direct.len(), 4);
    for case in CASES {
        let id = format!("copy-{case}");
        let event = direct.iter().find(|row| row["provider_call_id"] == id).unwrap();
        let supplied = file(case, "destination");
        assert_eq!(event["supplied_path"], supplied);
        assert_eq!(event["range_edit"]["source_path"], file(case, "source"));
        assert_eq!(event["range_edit"]["role"], "destination");
        assert_eq!(event["range_edit"]["result"]["fingerprint"], copied);
        assert_eq!(event["invocation_id"], settled(&id)["invocation_id"]);
        assert_ne!(event["invocation_id"], settled(&format!("delete-{case}"))["invocation_id"]);
        assert_eq!(event["before_sha256"], gev_ai::ailog::sha256_hex(DESTINATION));
        assert_eq!(event["after_sha256"], gev_ai::ailog::sha256_hex(COPIED));
        let diff = fs::read_to_string(dirs[0].join(event["payload"].as_str().unwrap())).unwrap();
        assert!(diff.starts_with(&format!("--- {supplied}\n+++ {supplied}\n")), "{diff}");
        assert!(diff.contains("\n+A\n+B\n"), "{diff}");
    }
    let delete = direct.iter().find(|row| row["provider_call_id"] == "delete-relocated").unwrap();
    assert_eq!(delete["supplied_path"], file("relocated", "source"));
    assert_eq!(delete["invocation_id"], settled("delete-relocated")["invocation_id"]);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_edit_profile_can_be_set_and_reset_independently_of_shell() {
    let stub = shell_stub(vec![
        edit_proposal("before", "after"),
        sse_reply(REPLY),
        sse_reply(REPLY),
    ]);
    let home = shell_home(&stub);
    let file = home.root.join("work/edit-fixture.txt");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"before").unwrap();
    let set = home.run_with_env(&["config", "set", "shell", "edit_tool", "off"], &[]);
    assert_eq!(set.status.code(), Some(0), "{}", stderr(&set));
    let setting = || {
        let list = home.run_with_env(&["config", "list", "shell", "--json"], &[]);
        assert_eq!(list.status.code(), Some(0), "{}", stderr(&list));
        let rows: Vec<serde_json::Value> = serde_json::from_slice(&list.stdout).unwrap();
        rows.into_iter()
            .find(|row| row["key"] == "edit_tool")
            .unwrap()
    };
    assert_eq!(setting()["value"], "off");
    assert_eq!(setting()["source"], "profile");
    let selected = home.run(&["profile", "use", "shell"]);
    assert_eq!(selected.status.code(), Some(0), "{}", stderr(&selected));
    for (name, flags) in [
        ("from-shell", &["--from", "shell"][..]),
        ("from-effective", &["--from-effective"][..]),
    ] {
        let mut args = vec!["profile", "create", name];
        args.extend_from_slice(flags);
        let captured = home.run(&args);
        assert_eq!(captured.status.code(), Some(0), "{}", stderr(&captured));
        let profile =
            gev_ai::profile::load_profile(&home.ai().parent().unwrap().join("profiles"), name)
                .unwrap();
        assert_eq!(profile.edit_tool, Some(false));
    }
    let output = shell_command(&home, &["--profile", "shell", "question"], &[])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(std::fs::read(file).unwrap(), b"before");
    let reset = home.run_with_env(&["config", "unset", "shell", "edit_tool"], &[]);
    assert_eq!(reset.status.code(), Some(0), "{}", stderr(&reset));
    assert_eq!(setting()["value"], "on");
    assert_eq!(setting()["source"], "default");
    let output = shell_command(&home, &["--profile", "shell", "question"], &[])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let requests: Vec<serde_json::Value> = stub
        .bodies()
        .iter()
        .map(|body| serde_json::from_str(body).unwrap())
        .collect();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0]["tools"][0]["function"]["name"], "shell");
    assert!(requests[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| tool["function"]["name"] != "edit"));
    let messages = requests[1]["messages"].as_array().unwrap();
    assert!(messages
        .iter()
        .any(|m| m["tool_call_id"] == "provider-edit-fixture"
            && m["content"]
                .as_str()
                .unwrap()
                .contains("edit was not advertised")));
    assert!(requests[2]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["function"]["name"] == "edit"));
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_embedded_shell_runs_repeat_commands_and_feeds_results_back() {
    use std::process::Stdio;

    let command = r#"{"command":"echo ran >> execution-marker; echo c2-shell-output; exit 7"}"#;
    let batch = native_shell_reply(&[
        shell_call(9, "call_second", command),
        shell_call(2, "call_first", command),
        shell_call(6, "call_refused", r#"{"command":42}"#),
    ]);
    let stub = shell_stub(vec![batch, sse_reply(REPLY)]);
    let home = shell_home(&stub);
    let logs = home.root.join("capture");
    let mut child = shell_command(
        &home, &["--profile", "shell", "question"], &[("GEV_AI_LOG_DIR", &logs)],
    ).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"piped-document-canary\n").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert!(stderr(&output).contains("exit 7"), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        !err.lines().any(|line| line.trim_start().starts_with("c2-shell-output")),
        "shell output echoed on display:\n{err}"
    );
    assert_eq!(
        std::fs::read_to_string(home.root.join("work/execution-marker")).unwrap().lines().collect::<Vec<_>>(),
        ["ran", "ran"],
    );
    let requests = stub.bodies();
    assert_eq!(requests.len(), 2);
    let initial: serde_json::Value = serde_json::from_str(&requests[0]).unwrap();
    assert!(requests[0].contains("piped-document-canary"));
    assert_eq!(initial["messages"][0]["content"], "");
    assert_eq!(initial["tools"][0]["function"]["name"], "shell");
    let follow: serde_json::Value = serde_json::from_str(&requests[1]).unwrap();
    let messages = follow["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 6);
    assert_eq!(messages[2]["tool_calls"][0]["id"], "call_first");
    assert_eq!(messages[2]["tool_calls"][1]["id"], "call_refused");
    assert_eq!(messages[2]["tool_calls"][2]["id"], "call_second");
    for (result, id) in messages[3..].iter().zip(["call_first", "call_refused", "call_second"]) {
        assert_eq!(result["role"], "tool");
        assert_eq!(result["tool_call_id"], id);
    }
    assert!(messages[3]["content"].as_str().unwrap().contains("c2-shell-output"));
    assert!(messages[4]["content"].as_str().unwrap().contains("execution refused"));
    assert!(messages[5]["content"].as_str().unwrap().contains("c2-shell-output"));
    assert_eq!(stub.dropped(), 0);
    // Recording-tail diagnostics: this test has failed on Windows CI
    // with events.jsonl truncated before session_end (recorder close
    // family), so every recording assert below carries the last log
    // rows and gev's stderr — that shows whether a recording-close
    // warning/timeout was disclosed on stderr when the tail was lost.
    let dirs = session_dirs(&logs);
    assert_eq!(dirs.len(), 1, "one recorded session; gev stderr:\n{}", stderr(&output));
    let events_path = dirs[0].join("events.jsonl");
    let events_text = std::fs::read_to_string(&events_path).unwrap_or_else(|error| {
        panic!(
            "read {}: {error}; gev stderr:\n{}",
            events_path.display(),
            stderr(&output)
        )
    });
    let rows: Vec<serde_json::Value> = events_text
        .lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let tail_start = rows.len().saturating_sub(8);
    let diag = format!(
        "last {} of {} log rows:\n{}\ngev stderr:\n{}",
        rows.len() - tail_start,
        rows.len(),
        rows[tail_start..]
            .iter()
            .map(|row| row.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
        stderr(&output)
    );
    let ends: Vec<_> = rows.iter().filter(|row| row["kind"] == "execution_end").collect();
    assert_eq!(ends.len(), 2, "{diag}");
    assert_ne!(ends[0]["dispatch_id"], ends[1]["dispatch_id"]);
    assert_eq!(ends[0]["exit_code"], 7);
    assert_eq!(ends[1]["exit_code"], 7);
    let invokes: Vec<_> = rows.iter().filter(|row| row["kind"] == "native_invocation").collect();
    let results: Vec<_> = rows.iter().filter(|row| row["kind"] == "native_result").collect();
    let follow = rows.iter()
        .find(|row| row["kind"] == "request_start" && row["request_id"] == 2)
        .unwrap_or_else(|| panic!("second request_start row recorded; {diag}"));
    assert_eq!(invokes.len(), 3, "{diag}");
    assert_eq!(results.len(), 3, "{diag}");
    for index in 0..3 {
        let link = &follow["consumes"][index];
        assert_eq!(link["message_index"], index + 3);
        assert_eq!(link["origin_request"], 1);
        assert_eq!(link["invocation_id"], invokes[index]["invocation_id"]);
        assert_eq!(link["provider_call_id"], invokes[index]["provider_call_id"]);
        // native_result rows are recorded in settlement order (NT6 parallel
        // execution), so correlate by invocation_id, never by position.
        let result = results
            .iter()
            .find(|row| row["invocation_id"] == link["invocation_id"])
            .unwrap_or_else(|| panic!("every consumed invocation has a native_result row; {diag}"));
        assert_eq!(result["provider_call_id"], link["provider_call_id"], "{diag}");
    }
    let refused = results
        .iter()
        .find(|row| row["provider_call_id"] == "call_refused")
        .unwrap_or_else(|| panic!("refused call has a native_result row; {diag}"));
    assert_eq!(refused["status"], "refused", "{diag}");
    assert_eq!(rows.last().unwrap()["kind"], "session_end", "{diag}");
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_command_mode_with_a_shell_profile_remains_generation_only() {
    let generated = "echo generated >> execution-marker";
    let stub = shell_stub(vec![sse_reply(&format!("```sh\n{generated}\n```"))]);
    let home = shell_home(&stub);
    let output = shell_command(&home, &["--profile", "shell", "--no-log", "-c", "instruction"], &[])
        .stdin(std::process::Stdio::null()).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{generated}\n"));
    let requests = stub.bodies();
    assert_eq!(requests.len(), 1);
    let request: serde_json::Value = serde_json::from_str(&requests[0]).unwrap();
    assert!(request.get("tools").is_none(), "direct command routing stays tool-free");
    assert_eq!(stub.dropped(), 0);
    assert!(!home.root.join("work/execution-marker").exists());
    assert!(!home.home.join(".gev/sessions").exists());
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_shell_off_refuses_unsolicited_shell_with_edit_still_available() {
    for proposal in [false, true] {
        let mut replies = vec![sse_reply(REPLY)];
        if proposal {
            replies.insert(0, shell_proposal());
        }
        let stub = shell_stub(replies);
        let home = shell_home(&stub);
        let output = shell_command(&home, &["--no-shell", "--no-log", "--provider", "C2 Fixture", "question"], &[])
            .stdin(std::process::Stdio::null()).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(stdout(&output), format!("{REPLY}\n"));
        let err = stderr(&output);
        assert!(!err.contains("SHELL is enabled but execution is unavailable"), "{err}");
        assert!(err.len() <= 4096);
        assert!(!home.root.join("work/execution-marker").exists());
        assert!(!home.home.join(".gev/sessions").exists());
        let requests = stub.bodies();
        assert_eq!(requests.len(), if proposal { 2 } else { 1 });
        let request: serde_json::Value = serde_json::from_str(&requests[0]).unwrap();
        assert_eq!(request["tools"][0]["function"]["name"], "edit");
        assert!(request["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| tool["function"]["name"] != "shell"));
        if proposal {
            let follow: serde_json::Value = serde_json::from_str(&requests[1]).unwrap();
            assert!(follow["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["tool_call_id"] == "call_fixture"
                    && m["content"]
                        .as_str()
                        .unwrap()
                        .contains("shell was not advertised")));
        }
        assert_eq!(stub.dropped(), 0);
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_agent_flag_overrides_a_profile_disabling_shell() {
    let stub = shell_stub(vec![shell_proposal(), sse_reply(REPLY)]);
    let home = shell_home(&stub);
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::write(
        profiles.join("quiet.toml"),
        "provider = \"C2 Fixture\"\n[capabilities]\nshell = false\n",
    )
    .unwrap();
    let output = shell_command(&home, &["--profile", "quiet", "-a", "task"], &[])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(
        std::fs::read_to_string(home.root.join("work/execution-marker"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["ran"],
    );
    let requests = stub.bodies();
    assert_eq!(requests.len(), 2);
    let request: serde_json::Value = serde_json::from_str(&requests[0]).unwrap();
    assert_eq!(request["tools"][0]["function"]["name"], "shell");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_shell_resolution_failure_surfaces_as_a_tool_error() {
    let stub = shell_stub(vec![shell_proposal(), sse_reply(REPLY)]);
    let home = shell_home(&stub);
    let mut command = shell_command(&home, &["--profile", "shell", "question"], &[]);
    for name in [
        "PATH",
        "Path",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "LOCALAPPDATA",
    ] {
        command.env_remove(name);
    }
    let output = command
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert!(!home.root.join("work/execution-marker").exists());
    let requests = stub.bodies();
    assert_eq!(requests.len(), 2);
    let first: serde_json::Value = serde_json::from_str(&requests[0]).unwrap();
    assert_eq!(
        first["tools"][0]["function"]["name"], "shell",
        "SHELL is advertised even when shell resolution cannot succeed"
    );
    assert!(
        requests[1].contains("no supported shell could be resolved"),
        "resolution failure is returned as a tool result: {}",
        requests[1]
    );
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_agent_flag_runs_autonomously_without_a_profile_and_records_by_default() {
    let stub = shell_stub(vec![shell_proposal(), sse_reply(REPLY)]);
    let home = agent_home("agent-default", &stub);
    let logs = home.root.join("logs");
    let ai_before = std::fs::read(home.ai()).unwrap();
    let output = shell_command(
        &home,
        &["-a", "task"],
        &[("GEV_AI_LOG_DIR", &logs)],
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(
        std::fs::read_to_string(home.root.join("work/execution-marker"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["ran"],
    );
    assert!(!home.ai().parent().unwrap().join("profiles").exists());
    assert_eq!(std::fs::read(home.ai()).unwrap(), ai_before);
    assert!(!home.state().exists(), "an agent ask writes no state");

    let err = stderr(&output);
    assert!(
        err.contains("C2 Fixture | fixture-model"),
        "provider/model announcement restored: {err}"
    );
    assert!(err.contains("exit 7"), "actual failure remains visible: {err}");
    assert!(!err.contains("dispatch"), "dispatch IDs are not routine output: {err}");
    assert!(!err.contains("capture"), "capture detail is not routine output: {err}");
    assert!(!err.contains("cleanup complete"), "successful cleanup is not routine output: {err}");
    assert!(!err.contains("provider request or turn reported a problem"), "{err}");

    let rows: Vec<serde_json::Value> =
        std::fs::read_to_string(session_dirs(&logs)[0].join("events.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    assert_eq!(rows[0]["kind"], "session_start");
    let start = rows.iter().find(|row| row["kind"] == "execution_start").unwrap();
    let end = rows.iter().find(|row| row["kind"] == "execution_end").unwrap();
    assert_eq!(start["dispatch_id"], end["dispatch_id"]);
    assert_eq!(end["capture_status"], "complete");
    assert_eq!(end["cleanup"], "complete");
    assert_eq!(rows.last().unwrap()["kind"], "session_end");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_agent_records_by_default_even_without_a_command() {
    let stub = shell_stub(vec![sse_reply(REPLY)]);
    let home = agent_home("agent-record-nocommand", &stub);
    let logs = home.root.join("logs");
    let output = shell_command(
        &home,
        &["-a", "task"],
        &[("GEV_AI_LOG_DIR", &logs)],
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let dirs = session_dirs(&logs);
    assert_eq!(dirs.len(), 1, "effective SHELL records by default");
    let text = std::fs::read_to_string(dirs[0].join("events.jsonl")).unwrap();
    assert!(text.contains("\"kind\":\"session_start\""));
    assert!(text.contains("\"kind\":\"session_end\""));
    assert!(!text.contains("\"kind\":\"execution_start\""));
    assert!(!home.ai().parent().unwrap().join("profiles").exists());
    assert!(!home.state().exists());
    let err = stderr(&output);
    assert!(err.contains("C2 Fixture | fixture-model"), "{err}");
    assert!(!err.contains("shell execution"), "clean no-command ask is quiet: {err}");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn production_agent_combines_with_provider_override_and_clean_success_output() {
    let proposal = native_shell_reply(&[shell_call(0, "call_fixture",
        r#"{"command":"echo ran >> execution-marker"}"#,
    )]);
    let stub = shell_stub(vec![proposal, sse_reply(REPLY)]);
    let home = TempHome::new("agent-provider");
    std::fs::write(
        home.ai(),
        format!(
            "log_dir = \"\"\n[[providers]]\nname = \"First\"\nbase_url = {:?}\nmodel = \"first-model\"\nauth = \"none\"\n[[providers]]\nname = \"DeepSeek\"\nbase_url = {:?}\nmodel = \"ds-model\"\nauth = \"none\"\n",
            stub.base_url, stub.base_url
        ),
    )
    .unwrap();
    std::fs::write(home.state(), "ai_provider = \"First\"\n").unwrap();
    let ai_before = std::fs::read(home.ai()).unwrap();
    let state_before = std::fs::read(home.state()).unwrap();
    let output = shell_command(
        &home,
        &["-a", "--provider", "DeepSeek", "task"],
        &[],
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(
        std::fs::read_to_string(home.root.join("work/execution-marker"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["ran"],
    );
    let requests = stub.bodies();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].contains("\"model\":\"ds-model\""), "{}", requests[0]);
    assert!(requests[0].contains("task"));
    let err = stderr(&output);
    assert!(err.contains("DeepSeek | ds-model"), "{err}");
    assert!(!err.contains("shell execution"), "successful execution is routine: {err}");
    assert!(!err.contains("dispatch"), "{err}");
    assert!(!err.contains("capture"), "{err}");
    assert!(!err.contains("cleanup"), "{err}");
    assert_eq!(std::fs::read(home.ai()).unwrap(), ai_before);
    assert_eq!(std::fs::read(home.state()).unwrap(), state_before);
    let profiles = home.ai().parent().unwrap().join("profiles");
    let default = gev_ai::profile::load_profile_effective(&profiles, "default")
        .expect("the default profile migrated from legacy state");
    assert_eq!(default.provider.as_deref(), Some("First"));
    let sessions = home.home.join(".gev").join("sessions");
    let files = walk_files(&sessions);
    let events: Vec<_> = files.iter().filter(|p| p.ends_with("events.jsonl")).collect();
    assert_eq!(events.len(), 1, "empty log_dir falls through to ~/.gev/sessions: {files:?}");
    let text = std::fs::read_to_string(sessions.join(&events[0])).unwrap();
    assert!(text.contains("\"session_start\""));
    assert!(text.contains("\"session_end\""));
    assert!(!err.contains("no log directory could be resolved"), "{err}");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn production_no_shell_daemon_combinations_are_rejected_before_sending() {
    let stub = start_stub(REPLY);
    let home = agent_home("agent-conflicts", &stub);
    for (args, expected) in [
        (&["--no-shell", "--backend", "daemon", "task"][..], "--backend daemon"),
        (&["--no-shell", "--session", "new", "task"][..], "--session"),
        (&["--no-shell", "--detach", "task"][..], "--detach"),
    ] {
        let output = home.run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {}", stderr(&output));
        assert_eq!(stdout(&output), "", "{args:?}");
        let err = stderr(&output);
        assert!(err.contains("--no-shell"), "{args:?}: {err}");
        assert!(err.contains(expected), "{args:?}: {err}");
    }
    assert!(stub.heads().is_empty(), "usage errors send nothing");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn production_provider_errors_are_actionable_bounded_redacted_and_recorded_privately() {
    let http_body = format!(
        "{{\"error\":{{\"message\":\"bad request for key {CANARY}\"}}}}"
    );
    let http_response = format!(
        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        http_body.len(),
        http_body
    );
    let sse_event = serde_json::json!({
        "error": {"message": format!("stream failed for {CANARY}")}
    })
    .to_string();
    let sse_response = sse_raw_response(&[sse_event]);
    let huge = format!(
        "{{\"error\":{{\"message\":\"{}\"}}}}",
        "x".repeat(10000)
    );
    let huge_response = format!(
        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        huge.len(),
        huge
    );
    let mut responses = vec![http_response, sse_response, huge_response].into_iter();
    let stub = start_stub_with_response(
        move || responses.next().expect("scripted provider response"),
        || {},
    );

    for (tag, args, expected_status, expected_detail, log_fragment) in [
        (
            "http400",
            vec!["--log", "question"],
            "HTTP 400",
            "bad request for key [redacted]",
            Some("http400"),
        ),
        (
            "sse200",
            vec!["--log", "question"],
            "HTTP 200",
            "stream failed for [redacted]",
            Some("sse200"),
        ),
        ("huge", vec!["question"], "HTTP 500", "…", None),
    ] {
        let home = canary_home(tag, &stub);
        let logs = home.root.join(format!("{}.logs", log_fragment.unwrap_or("none")));
        let output = if let Some(_) = log_fragment {
            home.run_with_env(&args, &[("GEV_AI_LOG_DIR", &logs)])
        } else {
            home.run(&args)
        };
        assert_eq!(output.status.code(), Some(1), "{tag}: {}", stderr(&output));
        assert_eq!(stdout(&output), "", "{tag}");
        let err = stderr(&output);
        assert!(err.contains(expected_status), "{tag}: {err}");
        assert!(err.contains(expected_detail), "{tag}: {err}");
        assert!(!err.contains(CANARY), "{tag}: secret leaked: {err}");
        assert!(!err.contains("provider request or turn reported a problem"), "{tag}: {err}");
        assert!(err.len() <= 4096, "{tag}: error bounded: {}", err.len());
        if let Some(_) = log_fragment {
            let files = walk_files(&logs);
            assert!(files.iter().any(|p| p.ends_with("events.jsonl")), "{tag}: recorded");
            let mut saw_redaction = false;
            for relative in &files {
                let bytes = std::fs::read(logs.join(relative)).unwrap();
                assert!(
                    !bytes.windows(CANARY.len()).any(|w| w == CANARY.as_bytes()),
                    "{tag}: recording leaked secret in {}",
                    relative.display()
                );
                if bytes.windows(10).any(|w| w == b"[redacted]") {
                    saw_redaction = true;
                }
            }
            assert!(saw_redaction, "{tag}: recording scrub is visible");
        }
    }
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn production_empty_and_reasoning_only_responses_fail_without_execution() {
    let empty = sse_raw_response(&[
        serde_json::json!({"choices": [], "usage": {"prompt_tokens": 1, "completion_tokens": 0}})
            .to_string(),
    ]);
    let whitespace = sse_raw_response(&[
        serde_json::json!({"choices": [{"delta": {"content": "   \n\t "}, "finish_reason": "stop"}]}).to_string(),
    ]);
    let reasoning_proposal = format!(
        "<:SHELL_Start:>\n{}\n<:SHELL_End:>",
        serde_json::json!({"command": "echo from-reasoning > reasoning-marker"})
    );
    let reasoning = sse_raw_response(&[
        serde_json::json!({"choices": [{"delta": {"reasoning": reasoning_proposal}, "finish_reason": "stop"}]}).to_string(),
    ]);
    let responses = vec![empty.clone(), whitespace, reasoning, empty];
    let mut responses = responses.into_iter();
    let stub = start_stub_with_response(
        move || responses.next().expect("scripted provider response"),
        || {},
    );
    let home = agent_home("empty-responses", &stub);

    for (tag, diagnostic) in [
        ("empty", "no streamed answer or finish_reason"),
        ("whitespace", "empty answer"),
    ] {
        let output = home.run(&["--no-shell", "question"]);
        assert_eq!(output.status.code(), Some(1), "{tag}: {}", stderr(&output));
        assert_eq!(stdout(&output), "", "{tag}: no successful answer");
        let err = stderr(&output);
        assert!(err.contains(diagnostic), "{tag}: {err}");
        assert!(!err.contains("provider request or turn reported a problem"), "{tag}: {err}");
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    {
        let output = shell_command(&home, &["-a", "task"], &[])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        assert_eq!(stdout(&output), "");
        let err = stderr(&output);
        assert!(err.contains("empty answer"), "{err}");
        assert!(!err.contains("provider request or turn reported a problem"), "{err}");
        assert!(
            !home.root.join("work/reasoning-marker").exists(),
            "reasoning was not executed as a command"
        );
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = home.run(&["-a", "task"]);
    }

    let output = home.run(&["-c", "instruction"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(stdout(&output), "");
    let err = stderr(&output);
    assert!(err.contains("the model returned no command"), "{err}");
    assert!(!err.contains("provider request or turn reported a problem"), "{err}");
    assert_eq!(stub.bodies().len(), if cfg!(any(windows, target_os = "linux", target_os = "macos")) { 4 } else { 3 });
    assert_eq!(stub.dropped(), 0);
}

impl Stub {
    fn heads(&self) -> Vec<String> {
        lock_unpoisoned(&self.heads).clone()
    }

    /// The request bodies, verbatim, in arrival
    /// order — what actually reached the provider.
    fn bodies(&self) -> Vec<String> {
        lock_unpoisoned(&self.bodies).clone()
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

// ---- Temp config home ----------------------------

struct TempHome {
    root: gev_ai::temp::TestDir,
    home: PathBuf,
}

impl TempHome {
    fn new(tag: &str) -> TempHome {
        let root = gev_ai::temp::TestDir::new(&format!("gev-a8a1-{tag}"));
        let home = root.join("home");
        let cfg = home.join(".config").join("gev");
        std::fs::create_dir_all(&cfg).unwrap();
        // The controlled descriptor goes on the
        // config directory BEFORE any file lands in
        // it, so the file credential store's posture
        // judgment is of a descriptor the test chose.
        gev_ai::gevcard::test_support::apply_controlled_directory_descriptor(&cfg)
            .unwrap();
        TempHome { root, home }
    }

    fn ai(&self) -> PathBuf {
        self.home.join(".config").join("gev").join("ai.toml")
    }

    fn state(&self) -> PathBuf {
        self.home.join(".config").join("gev").join("state.toml")
    }

    fn write_file_policy(&self) {
        std::fs::write(self.ai(), "[gevcard]\nstorage = \"file\"\n").unwrap();
    }

    /// Set a top-level ai.toml key (before any table header).
    fn set_top_level(&self, line: &str) {
        let text = std::fs::read_to_string(self.ai()).unwrap_or_default();
        std::fs::write(self.ai(), format!("{line}\n{text}")).unwrap();
    }

    /// Run the real `gev` binary with this temp
    /// home as its HOME, from a neutral working
    /// directory inside the fixture (so the
    /// existing-file shape rule sees only what the
    /// fixture put there).
    fn run(&self, args: &[&str]) -> Output {
        self.run_with_env(args, &[])
    }

    /// `run`, with extra environment for the child
    /// (the log tests point `GEV_AI_LOG_DIR` into
    /// the fixture home this way).
    fn run_with_env(&self, args: &[&str], extra_env: &[(&str, &std::path::Path)]) -> Output {
        self.command(args, extra_env).output().expect("the gev binary runs")
    }

    fn command(&self, args: &[&str], extra_env: &[(&str, &std::path::Path)]) -> Command {
        let workdir = self.root.join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gev"));
        cmd.args(args)
            .current_dir(&workdir)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            // Never inherit the developer's recording override:
            // tests must not touch the real user's recording tree.
            .env_remove("GEV_AI_LOG_DIR")
            .env_remove("GEV_CONFIG_DIR");
        for (name, value) in extra_env {
            cmd.env(name, value);
        }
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
        cmd
    }
}

impl Drop for TempHome {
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

const SECRET: &str = "<redacted>";
const REPLY: &str = "Alpha answers from the CLI.";

/// A home whose one Stored provider points at the
/// stub, with its credential stored under the
/// file backend (consent approved, in-fixture).
fn stored_home(tag: &str, stub: &Stub) -> TempHome {
    let home = TempHome::new(tag);
    home.write_file_policy();
    let (ai, state) = (home.ai(), home.state());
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
    home
        .store_credential(&id, &stub.base_url);
    home
}

impl TempHome {
    fn store_credential(&self, id: &str, base_url: &str) {
        self.store_credential_value(id, base_url, SECRET);
    }

    fn store_credential_value(&self, id: &str, base_url: &str, value: &str) {
        let envelope = CredentialEnvelope::new(base_url.to_string(), value).unwrap();
        let outcome = gev_ai::manage::setup_credential(
            &self.ai(),
            PlaintextConsent::Approved,
            id,
            &envelope,
        )
        .expect("the setup wrapper runs");
        assert!(
            matches!(outcome, SetupOutcome::Complete { .. }),
            "the credential stores: {outcome:?}"
        );
    }
}

// ---- The tests -----------------------------------

#[test]
fn resume_hint_is_printed_only_when_the_session_was_recorded() {
    let stub = start_stub(REPLY);
    let home = stored_home("resume-hint", &stub);
    let logs = home.root.join("logs");
    let env: [(&str, &std::path::Path); 1] = [("GEV_AI_LOG_DIR", &logs)];

    let output = home.run_with_env(&["first question"], &env);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let dirs = session_dirs(&logs);
    assert_eq!(dirs.len(), 1);
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dirs[0].join("state.json")).unwrap()).unwrap();
    let id = state["session_id"].as_str().unwrap();
    let err = stderr(&output);
    assert!(
        err.contains(&format!("gev session resume {id}")),
        "recorded session prints the exact resume command: {err}"
    );

    let output = home.run_with_env(&["--no-log", "second question"], &env);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(
        !stderr(&output).contains("gev session resume"),
        "--no-log prints no resume hint: {}",
        stderr(&output)
    );

    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("unrecorded.toml"),
        "provider = \"Cli Alpha\"\nrecording = \"off\"\n",
    )
    .unwrap();
    let output = home.run_with_env(&["--profile", "unrecorded", "third question"], &env);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(
        !stderr(&output).contains("gev session resume"),
        "recording = off prints no resume hint: {}",
        stderr(&output)
    );
    assert_eq!(session_dirs(&logs).len(), 1, "unrecorded asks create no session dir");
}

#[test]
fn ask_end_to_end_against_a_stored_credential() {
    let stub = start_stub(REPLY);
    let home = stored_home("e2e", &stub);
    let output = home.run(&["What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"), "stdout is exactly the Final answer");
    let heads = stub.heads();
    assert_eq!(heads.len(), 1, "exactly one request reached the stub");
    let auth = heads[0]
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
        .unwrap_or("")
        .to_ascii_lowercase();
    assert!(
        auth.contains(&format!("bearer {SECRET}").to_lowercase()),
        "the stub saw the stored credential as the Bearer key: {auth}"
    );
    assert_eq!(stub.dropped(), 0, "the stub dropped no connection");
}

#[test]
fn path_like_arguments_are_rejected_before_any_request() {
    let stub = start_stub(REPLY);
    let home = stored_home("reject", &stub);
    for arg in ["src/main.rs", "notes.md"] {
        let output = home.run(&[arg]);
        assert_eq!(output.status.code(), Some(2), "{arg} is a usage error");
        assert!(
            stderr(&output).contains("gev open"),
            "the rejection names the remedy: {}",
            stderr(&output)
        );
        assert_eq!(stdout(&output), "", "nothing reaches stdout");
    }
    assert!(stub.heads().is_empty(), "no request was made for either input");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn near_miss_subcommands_are_rejected_before_any_request() {
    let stub = start_stub(REPLY);
    let home = stored_home("near-miss", &stub);
    for (arg, intended) in [
        ("conifg", "config"),
        ("sesion", "session"),
        ("modle", "model"),
        ("porfile", "profile"),
    ] {
        let output = home.run(&[arg]);
        assert_eq!(output.status.code(), Some(2), "{arg}: {}", stderr(&output));
        assert_eq!(stdout(&output), "", "{arg} prints no answer");
        let err = stderr(&output);
        assert!(
            err.contains(&format!("did you mean gev {intended}?")),
            "{arg} names the intended subcommand: {err}"
        );
    }
    assert!(stub.heads().is_empty(), "no model request was made");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn near_miss_guard_skips_short_words_and_keeps_passthrough_and_double_dash_override() {
    let stub = start_stub(REPLY);
    let home = stored_home("near-miss-pass", &stub);
    for (args, question) in [
        (&["hey"][..], "hey"),
        (&["opn"][..], "opn"),
        (&["what", "is", "config"][..], "what is config"),
        (&["--", "conifg"][..], "conifg"),
    ] {
        let output = home.run(args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {}", stderr(&output));
        assert_eq!(stdout(&output), format!("{REPLY}\n"), "{args:?}");
        let bodies = stub.bodies();
        assert!(
            bodies.last().is_some_and(|body| body.contains(question)),
            "{args:?} sent the question {question:?}: {bodies:?}"
        );
    }
    assert_eq!(stub.bodies().len(), 4, "one ask per passthrough");
    // `--` bypasses only the near-miss guard: the path-like guard still fires.
    let output = home.run(&["--", "main.rs"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("looks like a file path"),
        "{}",
        stderr(&output)
    );
    assert_eq!(stub.bodies().len(), 4, "the rejected path sent nothing");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn no_configuration_is_a_named_refusal() {
    let home = TempHome::new("noconfig");
    let output = home.run(&["hello", "there"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("no provider is configured"),
        "stderr names the situation: {}",
        stderr(&output)
    );
    assert_eq!(stdout(&output), "");
}

#[test]
fn a_missing_stored_credential_is_a_named_refusal() {
    let stub = start_stub(REPLY);
    let home = TempHome::new("absent");
    home.write_file_policy();
    let (ai, state) = (home.ai(), home.state());
    let id = gev_ai::manage::generate_credential_id(&ai, &state, "Cli Alpha");
    let provider = Provider {
        name: "Cli Alpha".to_string(),
        base_url: stub.base_url.clone(),
        model: "stub/alpha-1".to_string(),
        api_key_env: String::new(),
        auth: AuthMethod::Stored,
        credential: id,
    };
    let outcome = gev_ai::manage::add_provider(&ai, &state, &provider);
    assert!(matches!(
        outcome.definition,
        AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
    ));
    // No setup_credential: the store holds nothing.
    let output = home.run(&["What does alpha do?"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("stored credential is not in the credential store"),
        "stderr names the credential class: {}",
        stderr(&output)
    );
    assert!(stub.heads().is_empty(), "nothing was sent without a credential");
}

#[test]
fn a_removed_selected_provider_blocks_the_ask() {
    let stub = start_stub(REPLY);
    let home = TempHome::new("blocked");
    home.write_file_policy();
    let (ai, state) = (home.ai(), home.state());
    for name in ["Keeper", "Gone"] {
        let p = Provider {
            name: name.to_string(),
            base_url: stub.base_url.clone(),
            model: "stub/m".to_string(),
            api_key_env: String::new(),
            auth: AuthMethod::None,
            credential: String::new(),
        };
        let outcome = gev_ai::manage::add_provider(&ai, &state, &p);
        assert!(matches!(
            outcome.definition,
            AddDefinition::Appended { .. } | AddDefinition::StoredInState { .. }
        ));
    }
    let outcome = gev_ai::manage::select_provider(&ai, &state, "Gone");
    assert!(matches!(outcome, SelectOutcome::Landed { .. }));
    let outcome = gev_ai::manage::remove_provider(&ai, &state, "Gone", None);
    assert!(matches!(
        outcome.definition,
        RemoveDefinition::Removed { .. } | RemoveDefinition::AlreadyApplied
    ));
    assert!(outcome.selection_blocked, "the removal records its block");

    let output = home.run(&["What does keeper do?"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("blocked"),
        "stderr names the block: {}",
        stderr(&output)
    );
    assert!(
        stub.heads().is_empty(),
        "Keeper was not substituted: nothing reached the endpoint"
    );
}

/// Every file under `dir`, recursively (relative
/// paths, sorted) — the log-artifact walk.
fn walk_files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path.strip_prefix(dir).unwrap().to_path_buf());
            }
        }
    }
    out.sort();
    out
}

/// A log artifact, in the engine logger's terms
/// (`gev_ai::ailog::AiLogger::create`): a session
/// directory under the log base holding an
/// `events.jsonl` and a `payloads/` directory.
fn is_log_artifact(relative: &std::path::Path) -> bool {
    relative.ends_with("events.jsonl")
        || relative
            .components()
            .any(|c| c.as_os_str() == "payloads")
}

#[test]
fn a_no_shell_ask_writes_no_log_files() {
    // A chat-only ask stays unrecorded even with a destination.
    let stub = start_stub(REPLY);
    let home = stored_home("nolog", &stub);
    let logs = home.root.join("logs");
    let output = home.run_with_env(
        &["--no-shell", "--no-log", "What does alpha do?"],
        &[("GEV_AI_LOG_DIR", &logs)],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert!(
        !logs.exists(),
        "no log directory was created: {:?}",
        walk_files(&home.root)
    );
    let artifacts: Vec<_> = walk_files(&home.home)
        .into_iter()
        .filter(|p| is_log_artifact(p))
        .collect();
    assert!(artifacts.is_empty(), "no log artifacts in the home: {artifacts:?}");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn recorded_embedded_ask_persists_state_and_meta_and_unrecorded_writes_neither() {
    let stub = start_stub(REPLY);
    let home = stored_home("state-persist", &stub);
    let logs = home.root.join("logs");
    let output = home.run_with_env(
        &["--log", "What does alpha do?"],
        &[("GEV_AI_LOG_DIR", &logs)],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let dirs = session_dirs(&logs);
    assert_eq!(dirs.len(), 1);
    let dir = &dirs[0];
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["schema_version"], 1);
    assert_eq!(state["session_id"].as_str().unwrap().len() > 0, true);
    assert_eq!(state["title"], "What does alpha do?");
    assert_eq!(state["turns"], 1);
    assert_eq!(state["rounds"], 1);
    assert_eq!(state["last_provider"], "Cli Alpha");
    assert_eq!(state["last_model"], "stub/alpha-1");
    assert_eq!(state["last_answer"], REPLY);
    assert!(state["created"].as_str().unwrap().ends_with('Z'));
    assert!(state["last_active"].as_str().unwrap().ends_with('Z'));
    let history = state["history"].as_array().unwrap();
    assert!(history.iter().any(|message| {
        message["role"] == "user" && message["content"] == "What does alpha do?"
    }));
    assert!(history.iter().any(|message| {
        message["role"] == "assistant" && message["text"] == REPLY
    }));
    let turned = state["segment_tracker"]["next_round"].as_u64().unwrap();
    assert_eq!(turned, 2);

    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("meta.json")).unwrap()).unwrap();
    let mut keys: Vec<&str> = meta.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "created",
            "last_active",
            "last_model",
            "last_provider",
            "rounds",
            "session_id",
            "title",
            "turns",
        ]
    );
    for field in [
        "session_id",
        "title",
        "rounds",
        "turns",
        "created",
        "last_active",
        "last_provider",
        "last_model",
    ] {
        assert_eq!(meta[field], state[field], "meta field {field} matches state");
    }

    // An unrecorded ask in the same home writes no session state or metadata.
    let output = home.run_with_env(&["--no-shell", "--no-log", "Another question"], &[("GEV_AI_LOG_DIR", &logs)]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(session_dirs(&logs).len(), 1, "unrecorded ask creates no session");
    let persisted: Vec<PathBuf> = walk_files(&home.root)
        .into_iter()
        .filter(|path| {
            matches!(
                path.file_name().and_then(|name| name.to_str()),
                Some("state.json" | "meta.json")
            )
        })
        .collect();
    assert_eq!(persisted.len(), 2, "only the recorded session's files exist: {persisted:?}");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn session_state_write_failure_warns_and_the_turn_still_succeeds() {
    use std::process::Stdio;
    use std::sync::mpsc;

    let (seen, request) = mpsc::sync_channel(1);
    let (release, gate) = mpsc::channel();
    let stub = start_gated_stub(REPLY, move || {
        seen.send(()).unwrap();
        let _ = gate.recv_timeout(Duration::from_secs(15));
    });
    let home = stored_home("state-write-failure", &stub);
    let logs = home.root.join("logs");
    let child = home
        .command(&["--log", "What does alpha do?"], &[("GEV_AI_LOG_DIR", &logs)])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    request.recv_timeout(Duration::from_secs(10)).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let dir = loop {
        if let Some(dir) = session_dirs(&logs).into_iter().next() {
            break dir;
        }
        assert!(std::time::Instant::now() < deadline, "session directory created");
        std::thread::yield_now();
    };
    // A directory at the target path makes the atomic rename fail on every
    // supported platform.
    std::fs::create_dir(dir.join("state.json")).unwrap();
    release.send(()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert!(
        stderr(&output).contains("gev: session state:"),
        "write failure warns on stderr: {}",
        stderr(&output)
    );
    assert!(!dir.join("meta.json").exists(), "meta is not written without state");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn shell_profile_records_before_the_first_response_without_a_tool_call() {
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Instant;

    let (seen, request) = mpsc::sync_channel(1);
    let (release, gate) = mpsc::channel();
    let stub = start_gated_stub(REPLY, move || {
        seen.send(()).unwrap();
        let _ = gate.recv_timeout(Duration::from_secs(15));
    });
    let home = stored_home("shell-default", &stub);
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir(&profiles).unwrap();
    std::fs::write(
        profiles.join("research.toml"),
        "provider = \"Cli Alpha\"\n[capabilities]\nshell = true\n",
    ).unwrap();
    let logs = home.home.join(".gev").join("sessions");
    let child = home.command(&["--profile", "research", "What does alpha do?"], &[])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    request.recv_timeout(Duration::from_secs(10)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let events = loop {
        if let Some(dir) = session_dirs(&logs).first() {
            if let Ok(rows) = std::fs::read_to_string(dir.join("events.jsonl")) {
                if rows.lines().any(|line| line.contains("\"kind\":\"request_start\"") && line.ends_with('}')) {
                    break dir.join("events.jsonl");
                }
            }
        }
        assert!(Instant::now() < deadline, "request record while provider is held");
        std::thread::yield_now();
    };
    release.send(()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let rows: Vec<serde_json::Value> = std::fs::read_to_string(&events).unwrap().lines()
        .map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(rows[0]["kind"], "session_start");
    assert_eq!(rows.last().unwrap()["kind"], "session_end");
    assert!(!rows.iter().any(|row| row["kind"] == "execution_start"));
    let session_dir = events.parent().unwrap();
    assert!(session_dir.join("state.json").is_file());
    assert!(session_dir.join("meta.json").is_file());
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(session_dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["schema_version"], 1);
    assert_eq!(state["turns"], 1);
    assert_eq!(state["rounds"], 1);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn the_log_flag_writes_the_research_log() {
    // The same home and the same configured log
    // directory, WITH --log: the engine logger is
    // attached exactly as the editor attaches it,
    // and its session directory lands under the
    // log base with the session's records.
    let stub = start_stub(REPLY);
    let home = stored_home("withlog", &stub);
    let logs = home.root.join("logs");
    let output = home.run_with_env(
        &["--log", "What does alpha do?"],
        &[("GEV_AI_LOG_DIR", &logs)],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let files = walk_files(&logs);
    let events: Vec<_> = files.iter().filter(|p| p.ends_with("events.jsonl")).collect();
    assert_eq!(events.len(), 1, "one session's events file: {files:?}");
    assert!(
        files.iter().any(|p| p.components().any(|c| c.as_os_str() == "payloads")),
        "the session's payloads directory exists: {files:?}"
    );
    let text = std::fs::read_to_string(logs.join(&events[0])).unwrap();
    for kind in ["session_start", "turn_start", "request_start", "request_end", "turn_end"] {
        assert!(text.contains(&format!("\"{kind}\"")), "the log records {kind}: {text}");
    }
    assert!(
        !text.contains(SECRET),
        "the stored credential is scrubbed from the log: {text}"
    );
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn concurrent_embedded_processes_publish_distinct_sessions_in_one_root() {
    use std::process::Stdio;
    let stub = start_stub(REPLY);
    let home = stored_home("concurrent-recording", &stub);
    let logs = home.root.join("shared");
    let children: Vec<_> = (0..4).map(|_| {
        home.command(&["--log", "What does alpha do?"], &[("GEV_AI_LOG_DIR", &logs)])
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
    }).collect();
    for child in children {
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(stdout(&output), format!("{REPLY}\n"));
    }
    let dirs = session_dirs(&logs);
    assert_eq!(dirs.len(), 4);
    let mut identities = std::collections::BTreeSet::new();
    for dir in dirs {
        let text = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        let mut rows = text.lines().map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap());
        let start = rows.next().unwrap();
        let end = rows.last().unwrap();
        assert_eq!(start["kind"], "session_start");
        assert_eq!(end["kind"], "session_end");
        assert_eq!(start["session_id"], end["session_id"]);
        assert!(identities.insert(start["session_id"].as_str().unwrap().to_owned()));
        assert!(dir.join("state.json").is_file());
        assert!(dir.join("meta.json").is_file());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 4);
    }
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn the_log_flag_without_override_uses_the_persistent_session_root() {
    // A requested recording with no GEV_AI_LOG_DIR / log_dir uses the
    // canonical ~/.gev/sessions root under this fixture's HOME (never
    // the developer's real home).
    let stub = start_stub(REPLY);
    let home = stored_home("defaultlog", &stub);
    let output = home.run(&["--log", "What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let sessions = home.home.join(".gev").join("sessions");
    let files = walk_files(&sessions);
    let events: Vec<_> = files.iter().filter(|p| p.ends_with("events.jsonl")).collect();
    assert_eq!(events.len(), 1, "one session under ~/.gev/sessions: {files:?}");
    assert!(
        files.iter().any(|p| p.components().any(|c| c.as_os_str() == "payloads")),
        "the session payloads directory exists: {files:?}"
    );
    let text = std::fs::read_to_string(sessions.join(&events[0])).unwrap();
    for kind in ["session_start", "turn_start", "request_start", "request_end", "turn_end", "session_end"] {
        assert!(text.contains(&format!("\"{kind}\"")), "the log records {kind}: {text}");
    }
    assert!(
        !text.contains(SECRET),
        "the stored credential is scrubbed from the default-root log: {text}"
    );
    // No log artifacts elsewhere in the fixture home.
    let outside: Vec<_> = walk_files(&home.home)
        .into_iter()
        .filter(|p| is_log_artifact(p) && !p.starts_with(".gev"))
        .collect();
    assert!(outside.is_empty(), "no stray log artifacts: {outside:?}");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn log_destination_overrides_and_empty_config_falls_through() {
    let stub = start_stub(REPLY);
    let home = stored_home("overrides", &stub);
    let config_logs = home.root.join("config-logs");
    let env_logs = home.root.join("env-logs");
    let default_logs = home.home.join(".gev").join("sessions");
    home.set_top_level(&format!("log_dir = '{}'", config_logs.display()));

    // ai.toml log_dir beats the canonical default root.
    let output = home.run(&["--log", "What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(walk_files(&config_logs).iter().filter(|p| p.ends_with("events.jsonl")).count(), 1);
    assert!(!default_logs.exists(), "default root untouched when config overrides");
    assert_eq!(stub.bodies().len(), 1);

    // GEV_AI_LOG_DIR beats ai.toml.
    let output = home.run_with_env(
        &["--log", "What does alpha do?"],
        &[("GEV_AI_LOG_DIR", &env_logs)],
    );
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(walk_files(&env_logs).iter().filter(|p| p.ends_with("events.jsonl")).count(), 1);
    assert_eq!(
        walk_files(&config_logs).iter().filter(|p| p.ends_with("events.jsonl")).count(),
        1,
        "env override did not write to the config destination"
    );
    assert_eq!(stub.bodies().len(), 2);

    // An explicitly empty log_dir counts as unset and falls through
    // to the default sessions root, even with --log.
    let empty = stored_home("empty-config", &stub);
    empty.set_top_level("log_dir = \"\"");
    let output = empty.run(&["--log", "What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let empty_default = empty.home.join(".gev").join("sessions");
    let files = walk_files(&empty_default);
    let events: Vec<_> = files.iter().filter(|p| p.ends_with("events.jsonl")).collect();
    assert_eq!(events.len(), 1, "empty log_dir falls through: {files:?}");
    assert!(
        !stderr(&output).contains("no log directory could be resolved"),
        "no unresolved-directory warning: {}",
        stderr(&output)
    );
    assert_eq!(stub.bodies().len(), 3);
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn unwritable_default_recording_root_does_not_disrupt_inference() {
    let stub = start_stub(REPLY);
    let home = stored_home("blockedlog", &stub);
    // A regular file where ~/.gev would be makes the default root
    // impossible to create.
    std::fs::write(home.home.join(".gev"), b"not a directory").unwrap();
    let output = home.run(&["--log", "What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"), "inference still succeeds");
    assert!(
        stderr(&output).contains("could not be created"),
        "logging failure is reported: {}",
        stderr(&output)
    );
    assert_eq!(stub.bodies().len(), 1, "the provider request still ran");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn separate_invocations_do_not_share_conversation_history() {
    // Two separate gev processes, one stub: the
    // second request's body is a fresh conversation
    // — it carries its own question and no trace of
    // the first question or the first answer. Each
    // invocation is a fresh Session; nothing is
    // resumed from anywhere.
    let stub = start_stub(REPLY);
    let home = stored_home("history", &stub);
    let first = home.run(&["What does alpha do?"]);
    assert_eq!(first.status.code(), Some(0), "stderr: {}", stderr(&first));
    let second = home.run(&["Where does beta live?"]);
    assert_eq!(second.status.code(), Some(0), "stderr: {}", stderr(&second));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2, "one request per invocation");
    assert!(bodies[0].contains("What does alpha do?"));
    assert!(bodies[1].contains("Where does beta live?"));
    assert!(
        !bodies[1].contains("What does alpha do?"),
        "the second request carries no first question: {}",
        bodies[1]
    );
    assert!(
        !bodies[1].contains(REPLY),
        "the second request carries no first answer: {}",
        bodies[1]
    );
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn the_wire_carries_the_cli_system_prompt_not_the_editors() {
    // The CLI's own system prompt is empty and the
    // editor's document-protocol core never reaches
    // the wire on a CLI ask: the request body holds
    // no viewer/editor prompt text, and its system
    // message content is empty.
    let stub = start_stub(REPLY);
    let home = stored_home("prompt", &stub);
    let output = home.run(&["What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    let body = &bodies[0];
    assert!(
        !body.contains("code-outline viewer"),
        "no editor system prompt on the wire: {body}"
    );
    assert!(
        body.contains("{\"content\":\"\",\"role\":\"system\"}"),
        "the system message is the CLI's own, empty: {body}"
    );
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn default_profile_ask_sends_its_configured_system_prompt_extra() {
    let stub = start_stub(REPLY);
    let home = stored_home("default-prompt-extra", &stub);
    home.set_top_level("system_prompt_extra = \"Default extra layer\"");
    let output = home.run(&["--no-log", "What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    let body: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "Default extra layer");
    // The legacy ai.toml field migrated into the ordinary default profile.
    let profiles = home.home.join(".config").join("gev").join("profiles");
    let default_text = std::fs::read_to_string(profiles.join("default.toml")).unwrap();
    assert!(
        default_text.contains("system_prompt_extra = \"Default extra layer\""),
        "migrated default profile: {default_text}"
    );
    let ai_text = std::fs::read_to_string(home.ai()).unwrap();
    assert!(
        !ai_text.contains("system_prompt_extra"),
        "migrated legacy key left ai.toml: {ai_text}"
    );

    // A named profile keeps its own layer 1 on the wire.
    std::fs::write(
        profiles.join("research.toml"),
        "provider = \"Cli Alpha\"\nsystem_prompt_extra = \"Named extra layer\"\n",
    )
    .unwrap();
    let output = home.run(&["--no-log", "--profile", "research", "What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    let body: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "Named extra layer");

    // An empty extra stays an empty system message on the wire.
    std::fs::write(
        profiles.join("plain.toml"),
        "provider = \"Cli Alpha\"\n",
    )
    .unwrap();
    let output = home.run(&["--no-log", "--profile", "plain", "What does alpha do?"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 3);
    let body: serde_json::Value = serde_json::from_str(&bodies[2]).unwrap();
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "");
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn help_and_version_at_binary_level() {
    let home = TempHome::new("help");
    let output = home.run(&["--version"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "gev 0.1.0\n");
    let output = home.run(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    let main = stdout(&output);
    assert!(main.contains("USAGE"));
    assert!(!main.contains('\x1b'), "piped help is plain text");
    let output = home.run(&["--help-all"]);
    assert_eq!(output.status.code(), Some(0));
    let all = stdout(&output);
    assert!(all.contains("SESSIONS"));
    assert!(all.contains("EXIT CODES"));
    assert!(!all.contains('\x1b'), "piped help-all is plain text");
    let output = home.run(&["--no-color", "--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), main);
}

// ---- A8g: logging parity + redaction verification ---
//
// The A8b follow-up shipped the CLI's --log path in
// the editor's shape; A8g PROVES the two properties
// that were asserted but not verified end-to-end:
// (1) PARITY — the CLI's sessions carry the shared
// Session event-kind set (the same set the
// editor-shape test in ai/tests/ai_session.rs
// asserts over its own sessions: one Session, one
// logger, both hosts), each event timestamped and
// session-stamped, with the CLI's session_start
// naming its host; (2) REDACTION — a canary
// credential, seeded as the provider's real stored
// key and also embedded in a question and in a
// --file document (as a user might paste it), must
// appear NOWHERE in the produced log tree — events
// or payloads — while the scrub visibly acted.

const CANARY: &str = "sk-a8g-canary-7f3d9e2b1a4c5f6d";

/// `stored_home` with a canary as the credential
/// value, so the redaction grep has a string that
/// is unambiguously the secret.
fn canary_home(tag: &str, stub: &Stub) -> TempHome {
    let home = TempHome::new(tag);
    home.write_file_policy();
    let (ai, state) = (home.ai(), home.state());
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
    home.store_credential_value(&id, &stub.base_url, CANARY);
    home
}

/// The session directories under a log base.
fn session_dirs(logs: &std::path::Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(logs) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}

#[test]
fn a8g_log_redaction_verified_across_ask_document_and_model_flows() {
    let stub = start_stub(REPLY);
    let home = canary_home("a8gredact", &stub);
    let logs = home.root.join("logs");
    let log_env: [(&str, &std::path::Path); 1] = [("GEV_AI_LOG_DIR", &logs)];

    // The model flow first: status and list run
    // over the canary home — neither prints a key,
    // and neither writes a research log.
    let output = home.run(&["model"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(!stdout(&output).contains(CANARY), "model status prints no key");
    let output = home.run(&["model", "list"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(!stdout(&output).contains(CANARY), "model list prints no key");
    assert!(!logs.exists(), "the model flow writes no research log");

    // Ask flow, --log: the canary rides the
    // question itself, as a pasted key would.
    let question = format!("My key is {CANARY} — what does alpha do?");
    let output = home.run_with_env(&["--log", &question], &log_env);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));

    // Document flow, --log --file: the canary sits
    // in the document the turn is about.
    let doc = home.root.join("notes.txt");
    std::fs::write(
        &doc,
        format!("Alpha field notes.\nThe access key is {CANARY}.\nAlpha builds the widget.\n"),
    )
    .unwrap();
    let doc_arg = doc.display().to_string();
    let output = home.run_with_env(&["--log", "--file", &doc_arg, "Summarise this file"], &log_env);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(session_dirs(&logs).len(), 2, "two logged sessions so far");

    // A chat-only ask afterwards: no third session.
    let output = home.run_with_env(&["--no-shell", "--no-log", "What does alpha do?"], &log_env);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(session_dirs(&logs).len(), 2, "the unlogged ask added no session");

    // REDACTION: byte-search the ENTIRE log tree —
    // every events.jsonl and every payload file —
    // for the canary credential value.
    let files = walk_files(&logs);
    assert!(
        files.iter().filter(|p| p.ends_with("events.jsonl")).count() == 2,
        "both sessions recorded events: {files:?}"
    );
    assert!(
        files.iter().any(|p| p.components().any(|c| c.as_os_str() == "payloads")),
        "the sessions recorded payloads: {files:?}"
    );
    let mut saw_redaction = false;
    for relative in &files {
        // state.json/meta.json are resumable-session files, not research-log
        // artifacts: the canonical history and title round-trip verbatim.
        let name = relative.file_name().and_then(|name| name.to_str());
        if matches!(name, Some("state.json" | "meta.json")) {
            continue;
        }
        let bytes = std::fs::read(logs.join(relative)).unwrap();
        assert!(
            !bytes.windows(CANARY.len()).any(|w| w == CANARY.as_bytes()),
            "the credential value appears in {}",
            relative.display()
        );
        if bytes.windows(10).any(|w| w == b"[redacted]") {
            saw_redaction = true;
        }
    }
    assert!(
        session_dirs(&logs)
            .iter()
            .all(|dir| dir.join("state.json").is_file() && dir.join("meta.json").is_file()),
        "recorded embedded sessions persisted resumable state and metadata"
    );
    assert!(
        saw_redaction,
        "the scrub visibly acted: the embedded canary was replaced, not just absent"
    );

    // PARITY: every session's events carry the
    // shared Session kind set, each line a
    // timestamped, session-stamped JSON object;
    // session_start names the CLI host and records
    // key PRESENCE, never the key.
    for dir in session_dirs(&logs) {
        let text = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        let mut kinds: Vec<String> = Vec::new();
        for line in text.lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            assert!(v.get("ts").is_some(), "every event is timestamped: {line}");
            assert!(v.get("session_id").is_some(), "every event names its session: {line}");
            kinds.push(v["kind"].as_str().unwrap().to_string());
            if v["kind"] == "session_start" {
                assert_eq!(v["host"], "gev-cli", "the CLI names its host: {line}");
                assert_eq!(v["key_present"], true, "presence is recorded: {line}");
            }
        }
        for kind in ["session_start", "turn_start", "request_start", "request_end", "turn_end"] {
            assert!(kinds.iter().any(|k| k == kind), "the session records {kind}: {kinds:?}");
        }
    }
    assert_eq!(stub.dropped(), 0);
}

// ---- Session list/resume/delete + gev pro --------------------------------

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn write_session_meta(
    dir: &std::path::Path,
    id: &str,
    title: Option<&str>,
    rounds: u64,
    turns: u64,
    last_active: &str,
) {
    std::fs::create_dir_all(dir).unwrap();
    let meta = serde_json::json!({
        "session_id": id,
        "title": title,
        "rounds": rounds,
        "turns": turns,
        "created": "2026-12-27T00:00:00.000Z",
        "last_active": last_active,
        "last_provider": "Cli Alpha",
        "last_model": "stub/alpha-1",
    });
    std::fs::write(dir.join("meta.json"), serde_json::to_vec_pretty(&meta).unwrap()).unwrap();
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn session_list_orders_formats_truncates_skips_corrupt_and_handles_empty_root() {
    let home = TempHome::new("session-list");
    let root = home.root.join("fixture-sessions");
    let long_title = "a".repeat(200);
    write_session_meta(
        &root.join("1111-abcd"),
        "abcdef1234567890",
        Some(&long_title),
        2,
        2,
        "2026-12-27T09:00:00.000Z",
    );
    // Listing reads only meta.json: a corrupt state beside a valid meta
    // must not break the listing.
    std::fs::write(root.join("1111-abcd").join("state.json"), b"not json").unwrap();
    write_session_meta(
        &root.join("2222-18f5"),
        "18f502fb00000000",
        Some("what's anthropic stock price now"),
        1,
        1,
        "2026-12-27T10:30:00.000Z",
    );
    write_session_meta(
        &root.join("3333-2222"),
        "2222222233333333",
        None,
        2,
        2,
        "2026-12-27T11:00:00.000Z",
    );
    let corrupt = root.join("4444-deadbeef");
    std::fs::create_dir_all(&corrupt).unwrap();
    std::fs::write(corrupt.join("meta.json"), b"{not valid json").unwrap();
    let no_meta = root.join("5555-nometa");
    std::fs::create_dir_all(&no_meta).unwrap();
    std::fs::write(no_meta.join("events.jsonl"), b"{}\n").unwrap();

    let output = home.run_with_env(&["session", "list"], &[("GEV_AI_LOG_DIR", &root)]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert_eq!(
        lines[0],
        "[1] 22222222 • (untitled) • 2 rounds"
    );
    assert_eq!(
        lines[1],
        "[2] 18f502fb • what's anthropic stock price now • 1 round"
    );
    assert!(lines[2].starts_with("[3] abcdef12 • "), "{}", lines[2]);
    assert!(lines[2].ends_with(" • 2 rounds"), "{}", lines[2]);
    assert_eq!(lines[2].chars().count(), 80, "truncated to one terminal line: {}", lines[2]);
    assert!(lines[2].contains('…'), "truncation uses an ellipsis: {}", lines[2]);
    let err = stderr(&output);
    assert!(
        err.contains("warning") && err.contains("4444-deadbeef"),
        "corrupt meta is skipped with a warning naming its dir: {err}"
    );
    assert!(!err.contains("5555-nometa"), "dir without meta is skipped quietly: {err}");
    assert!(!text.contains("4444-deadbeef"));

    let empty = TempHome::new("session-list-empty");
    let empty_root = empty.root.join("does-not-exist");
    let output = empty.run_with_env(&["session", "list"], &[("GEV_AI_LOG_DIR", &empty_root)]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("no recorded sessions"), "{}", stderr(&output));
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn session_selector_index_prefix_ambiguity_and_delete_whole_dir() {
    let home = TempHome::new("session-delete");
    let root = home.root.join("fixture-sessions");
    write_session_meta(
        &root.join("a-18f5"),
        "18f502fb00000000",
        Some("Delete me by index"),
        1,
        1,
        "2026-12-27T12:00:00.000Z",
    );
    write_session_meta(
        &root.join("b-abcd11"),
        "abcd111100000000",
        Some("Delete me by prefix"),
        1,
        1,
        "2026-12-27T11:00:00.000Z",
    );
    write_session_meta(
        &root.join("c-abcd22"),
        "abcd222200000000",
        Some("Keep ambiguous sibling"),
        2,
        2,
        "2026-12-27T10:00:00.000Z",
    );
    write_session_meta(
        &root.join("d-ffff"),
        "ffff999900000000",
        Some("Keep other"),
        1,
        1,
        "2026-12-27T09:00:00.000Z",
    );
    let deleted_dir = root.join("a-18f5");
    for relative in ["segments/s.md", "trimmed-results/t.txt", "artifacts/a.txt"] {
        let path = deleted_dir.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"marker").unwrap();
    }

    let env = [("GEV_AI_LOG_DIR", root.as_path())];
    for (args, fragment) in [
        (&["session", "delete", "99"][..], "out of range"),
        (&["session", "delete", "abcd"][..], "ambiguous"),
        (&["session", "delete", "eeee"][..], "no recorded session"),
    ] {
        let output = home.run_with_env(args, &env);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {}", stderr(&output));
        assert!(stderr(&output).contains(fragment), "{args:?}: {}", stderr(&output));
    }

    let output = home.run_with_env(&["session", "delete", "1"], &env);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("18f502fb") && stderr(&output).contains("Delete me by index"));
    assert!(!deleted_dir.exists(), "the whole selected directory is removed");

    let output = home.run_with_env(&["session", "delete", "abcd11"], &env);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("abcd1111") && stderr(&output).contains("Delete me by prefix"));
    assert!(!root.join("b-abcd11").exists());
    assert!(root.join("c-abcd22").exists(), "the ambiguous sibling stays");

    let output = home.run_with_env(&["session", "list"], &env);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let listing = stdout(&output);
    assert!(!listing.contains("18f502fb"));
    assert!(!listing.contains("abcd1111"));
    assert!(listing.contains("abcd2222"));
    assert!(listing.contains("ffff9999"));
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn resume_end_to_end_appends_same_log_updates_state_and_uses_current_config() {
    resume_direct_edit(false);
    resume_direct_edit(true);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn resume_direct_edit(shell: bool) {
    use serde_json::Value;
    use std::process::Stdio;
    let stub = shell_stub(vec![
        sse_reply("seed answer"),
        if shell {
            edit_proposal("before resume", "after resume")
        } else {
            multi_file_edit_proposal()
        },
        sse_reply("follow-up answer"),
    ]);
    let home = stored_home("session-resume-e2e", &stub);
    let logs = home.root.join("logs");
    let env = [("GEV_AI_LOG_DIR", logs.as_path())];
    let output = home.run_with_env(&["--log", "Seed question"], &env);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "seed answer\n");
    let file = home.root.join("work/edit-fixture.txt");
    let (old, new) = if shell {
        ("before resume", "after resume")
    } else {
        ("before", "after")
    };
    std::fs::write(&file, old).unwrap();
    let other = home.root.join("work/other.txt");
    if !shell {
        std::fs::write(&other, "initial").unwrap();
    }
    let dirs = session_dirs(&logs);
    assert_eq!(dirs.len(), 1);
    let dir = dirs[0].clone();
    let events_path = dir.join("events.jsonl");
    let before_rows = std::fs::read_to_string(&events_path)
        .unwrap()
        .lines()
        .count();
    let state_before: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    let id = state_before["session_id"].as_str().unwrap().to_string();
    let directory_prefix = dir
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .strip_suffix(&format!("-{id}"))
        .unwrap();

    // Current config resolves fresh; the saved provider/model stay display-only.
    let ai = std::fs::read_to_string(home.ai()).unwrap();
    assert!(ai.contains("stub/alpha-1"));
    std::fs::write(home.ai(), ai.replace("stub/alpha-1", "stub/alpha-2")).unwrap();

    let mut args = vec!["session", "resume", directory_prefix];
    if !shell {
        args.push("--no-shell");
    }
    let mut child = home
        .command(&args, &env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"follow-up question\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let out = stdout(&output);
    assert_eq!(out, "seed answer\nfollow-up answer\n");
    let err = stderr(&output);
    assert!(err.contains("Seed question"), "header title: {err}");
    assert!(err.contains("Cli Alpha | stub/alpha-1"), "last provider/model header: {err}");
    assert!(err.contains("1 round") && err.contains("1 turn"), "rounds/turns header: {err}");
    assert!(err.contains("TURN SUMMARY"), "last turn summary shown: {err}");
    assert!(err.contains("> "), "loop prompt shown on stderr: {err}");

    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 3, "seed, local continuation and edit result");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), new);
    if !shell {
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "updated");
    }
    assert!(bodies[0].contains("stub/alpha-1"));
    let follow: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    let tools = follow["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["function"]["name"] == "edit"));
    assert_eq!(tools.iter().any(|tool| tool["function"]["name"] == "shell"), shell);
    let edit_result: serde_json::Value = serde_json::from_str(&bodies[2]).unwrap();
    let tool_message = edit_result["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["tool_call_id"] == "provider-edit-fixture")
        .unwrap();
    let content = tool_message["content"].as_str().unwrap();
    if shell {
        assert!(content.contains("Edited edit-fixture.txt: 1 replacement (line 1)."));
    } else {
        let result: Value = serde_json::from_str(content).unwrap();
        assert_eq!(result["status"], "succeeded");
        assert_eq!(result["files"].as_array().unwrap().len(), 2);
    }
    assert!(
        bodies[1].contains("stub/alpha-2"),
        "follow-up resolves current model"
    );
    let messages = follow["messages"].as_array().unwrap();
    assert!(messages.iter().any(|m| m["role"] == "user" && m["content"] == "Seed question"));
    assert!(messages.iter().any(|m| m["role"] == "assistant" && m["content"] == "seed answer"));
    assert!(messages.iter().any(|m| m["role"] == "user" && m["content"] == "follow-up question"));

    assert_eq!(session_dirs(&logs).len(), 1);
    let rows: Vec<serde_json::Value> = std::fs::read_to_string(&events_path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(rows.len() > before_rows);
    let resumed = rows
        .iter()
        .find(|row| row["kind"] == "session_resumed")
        .expect("session_resumed appended to the existing events.jsonl");
    assert_eq!(resumed["session_id"], id);
    let state_after: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state_after["session_id"], id);
    assert_eq!(state_after["created"], state_before["created"]);
    assert_eq!(state_after["turns"], 2);
    assert_eq!(state_after["last_answer"], "follow-up answer");
    assert_eq!(state_after["last_model"], "stub/alpha-2");
    let meta_after: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("meta.json")).unwrap()).unwrap();
    assert_eq!(meta_after["turns"], 2);

    // Restore the exact old text so replaying the saved call would mutate it.
    std::fs::write(&file, old).unwrap();
    if !shell {
        std::fs::write(&other, "initial").unwrap();
    }
    let reopened = home.run_with_env(&args, &env);
    assert_eq!(reopened.status.code(), Some(0), "{}", stderr(&reopened));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), old);
    assert_eq!(stub.bodies().len(), 3);
    if shell {
        assert_edit_sidecar(&dir, old.as_bytes(), new.as_bytes());
    } else {
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "initial");
        assert_multi_file_edit_log(&dir);
    }
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn resume_native_create_records_a_sidecar_and_never_replays_the_mutation() {
    use std::process::Stdio;

    let stub = shell_stub(vec![
        sse_reply("seed"),
        native_shell_reply(&[create_call(0, "create", "new.txt", "new\n")]),
        sse_reply("done"),
    ]);
    let home = stored_home("resume-create", &stub);
    let logs = home.root.join("logs");
    let env = [("GEV_AI_LOG_DIR", logs.as_path())];
    let seed = home.run_with_env(&["--log", "seed question"], &env);
    assert_eq!(seed.status.code(), Some(0), "{}", stderr(&seed));
    let args = ["session", "resume", "1", "--no-shell"];
    let mut resumed = home
        .command(&args, &env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    resumed
        .stdin
        .take()
        .unwrap()
        .write_all(b"Create a file\n")
        .unwrap();
    let output = resumed.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let path = home.root.join("work/new.txt");
    assert_eq!(std::fs::read(&path).unwrap(), b"new\n");

    std::fs::remove_file(&path).unwrap();
    let reopened = home.run_with_env(&args, &env);
    assert_eq!(reopened.status.code(), Some(0), "{}", stderr(&reopened));
    assert!(!path.exists());
    assert_eq!(stub.bodies().len(), 3);
    assert_create_sidecar(
        &session_dirs(&logs)[0],
        "new.txt",
        b"new\n",
        "--- /dev/null\n+++ new.txt\n@@ -0,0 +1,1 @@\n+new\n",
    );
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn resume_and_delete_refuse_a_locked_session_then_delete_removes_it() {
    use std::process::Stdio;
    let stub = shell_stub(vec![sse_reply("seed answer")]);
    let home = stored_home("session-lock-delete", &stub);
    let logs = home.root.join("logs");
    let env = [("GEV_AI_LOG_DIR", logs.as_path())];
    let output = home.run_with_env(&["--log", "Locked question"], &env);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let dir = session_dirs(&logs)[0].clone();
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    let id = state["session_id"].as_str().unwrap().to_string();

    let mut holder = home
        .command(&["session", "resume", "1"], &env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match gev_ai::session::state::probe_session_lock(&dir, &id) {
            Err(error) if error.contains("already open") => break,
            _ => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "resumed child acquired the session lock"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    let output = home.run_with_env(&["session", "resume", "1"], &env);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("already open") && stderr(&output).contains(&id),
        "lock refusal names the session: {}",
        stderr(&output)
    );
    let output = home.run_with_env(&["session", "delete", "1"], &env);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("already open") && stderr(&output).contains(&id),
        "delete refuses the locked session: {}",
        stderr(&output)
    );
    assert!(dir.exists());

    drop(holder.stdin.take());
    let output = holder.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("seed answer"));

    // Markers prove the whole directory goes away, not just metadata.
    for relative in ["segments/s.md", "trimmed-results/t.txt", "artifacts/a.txt"] {
        let path = dir.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"marker").unwrap();
    }
    let output = home.run_with_env(&["session", "delete", "1"], &env);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("18f") || err.contains(&id[..8]), "deleted short id: {err}");
    assert!(err.contains("Locked question"), "deleted title: {err}");
    assert!(!dir.exists(), "whole session dir removed");
    let output = home.run_with_env(&["session", "list"], &env);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("no recorded sessions"), "{}", stderr(&output));
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn longer_is_removed_with_pro_hint_and_quoted_pro_question_still_asks() {
    let stub = start_stub(REPLY);
    let home = stored_home("pro-routing", &stub);
    // `pro` is a subcommand only as the first argument: a quoted question
    // starting with "pro" remains an ordinary one-shot ask.
    let output = home.run(&["pro tips for rust"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].contains("pro tips for rust"), "{}", bodies[0]);

    // `--longer` is removed; every position errors with a pointer to `gev pro`
    // before any request is sent.
    for args in [
        &["--longer", "question"][..],
        &["question", "--longer"][..],
        &["-c", "instruction", "--longer"][..],
        &["--longer", "-c", "instruction"][..],
        &["--longer"][..],
    ] {
        let output = home.run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {}", stderr(&output));
        let err = stderr(&output);
        assert!(
            err.contains("--longer") && err.contains("gev pro"),
            "{args:?}: {err}"
        );
        assert_eq!(stdout(&output), "", "{args:?}");
    }
    assert_eq!(stub.bodies().len(), 1, "usage errors send nothing");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn resume_warns_and_continues_when_the_existing_log_cannot_be_opened() {
    use std::process::Stdio;
    let stub = shell_stub(vec![
        sse_reply("seed answer"),
        sse_reply("follow-up answer"),
    ]);
    let home = stored_home("session-resume-log-failure", &stub);
    let logs = home.root.join("logs");
    let env = [("GEV_AI_LOG_DIR", logs.as_path())];
    let output = home.run_with_env(&["--log", "Seed question"], &env);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let dir = session_dirs(&logs)[0].clone();
    let events = dir.join("events.jsonl");
    std::fs::remove_file(&events).unwrap();
    std::fs::create_dir(&events).unwrap();

    let mut child = home
        .command(&["session", "resume", "1"], &env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"follow-up question\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "seed answer\nfollow-up answer\n");
    let err = stderr(&output);
    assert!(err.contains("could not be opened"), "warns about the log: {err}");
    assert!(err.contains("resuming without logging"), "continues unrecorded: {err}");
    assert_eq!(session_dirs(&logs).len(), 1, "no new session directory created");
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["turns"], 2, "state saving still works in the pinned dir");
    assert_eq!(state["last_answer"], "follow-up answer");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn resume_with_agent_flag_uses_the_shell_loop_and_saves_state() {
    use std::process::Stdio;
    let stub = shell_stub(vec![sse_reply("seed answer"), sse_reply("shell follow-up")]);
    let home = stored_home("session-resume-agent", &stub);
    let logs = home.root.join("logs");
    let env = [("GEV_AI_LOG_DIR", logs.as_path())];
    let output = home.run_with_env(&["--log", "Seed question"], &env);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let dir = session_dirs(&logs)[0].clone();

    let mut child = home
        .command(&["session", "resume", "1", "-a"], &env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"agent follow-up\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "seed answer\nshell follow-up\n");
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[1].contains("\"tools\""), "shell advertised on resume -a");
    assert!(bodies[1].contains("agent follow-up"));
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["turns"], 2);
    assert_eq!(state["last_answer"], "shell follow-up");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn resume_advertises_schedule_unless_profile_disables_or_no_shell() {
    use std::process::Stdio;
    let stub = shell_stub(vec![sse_reply(REPLY); 6]);
    let home = stored_home("schedule-resume", &stub);
    let logs = home.root.join("logs");
    let env = [("GEV_AI_LOG_DIR", logs.as_path())];
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("no-schedule.toml"),
        "provider = \"Cli Alpha\"\nschedule_tool = false\n",
    )
    .unwrap();
    std::fs::write(
        profiles.join("shell-off.toml"),
        "provider = \"Cli Alpha\"\n[capabilities]\nshell = false\n",
    )
    .unwrap();

    let run_resume = |flags: &[&str]| {
        let mut args = vec!["session", "resume", "1"];
        args.extend_from_slice(flags);
        let mut child = home
            .command(&args, &env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"follow-up question\n")
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let has_schedule = |index: usize| {
        let body: serde_json::Value = serde_json::from_str(&stub.bodies()[index]).unwrap();
        body["tools"]
            .as_array()
            .is_some_and(|tools| tools.iter().any(|tool| tool["function"]["name"] == "schedule"))
    };

    let seed = home.run_with_env(&["--log", "Seed question"], &env);
    assert_eq!(seed.status.code(), Some(0), "{}", stderr(&seed));
    assert_eq!(stdout(&seed), format!("{REPLY}\n"));
    for (index, flags, expected) in [
        (1, &[][..], true),
        (2, &["-a"][..], true),
        (3, &["--profile", "shell-off"][..], true),
        (4, &["--no-shell"][..], false),
        (5, &["--profile", "no-schedule"][..], false),
    ] {
        let output = run_resume(flags);
        assert_eq!(output.status.code(), Some(0), "resume {flags:?}: {}", stderr(&output));
        assert_eq!(stdout(&output), format!("{REPLY}\n{REPLY}\n"));
        assert_eq!(has_schedule(index), expected, "resume {flags:?}");
    }
    assert_eq!(stub.dropped(), 0);
}

#[test]
fn temperature_profile_reaches_request_and_default_omits_field() {
    let stub = start_stub(REPLY);
    let home = agent_home("temperature", &stub);
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("temp.toml"),
        "provider = \"C2 Fixture\"\ntemperature = 0.7\n",
    )
    .unwrap();
    let output = home.run(&["--no-shell", "--no-log", "--profile", "temp", "question"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let output2 = home.run(&["--no-shell", "--no-log", "question"]);
    assert_eq!(output2.status.code(), Some(0), "stderr: {}", stderr(&output2));
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    let warm: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    let cold: serde_json::Value = serde_json::from_str(&bodies[1]).unwrap();
    assert_eq!(warm["temperature"], serde_json::json!(0.7));
    assert!(warm.to_string().contains("\"temperature\":0.7"));
    assert!(cold.get("temperature").is_none(), "unset sends nothing: {}", bodies[1]);
}

#[test]
fn recording_profile_off_runs_shell_without_log_and_log_flag_overrides() {
    let stub = shell_stub(vec![shell_proposal(), sse_reply(REPLY), sse_reply(REPLY)]);
    let home = shell_home(&stub);
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::write(
        profiles.join("off.toml"),
        "provider = \"C2 Fixture\"\nrecording = \"off\"\n[capabilities]\nshell = true\n",
    )
    .unwrap();
    let logs = home.root.join("logs-recording");
    let output = shell_command(
        &home,
        &["--profile", "off", "question"],
        &[("GEV_AI_LOG_DIR", &logs)],
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert_eq!(
        std::fs::read_to_string(home.root.join("work/execution-marker"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["ran"],
        "shell ran while recording was off"
    );
    assert!(!logs.exists() || session_dirs(&logs).is_empty(), "no log written");

    // --log forces recording on for one ask despite the profile setting.
    let output = shell_command(
        &home,
        &["--profile", "off", "--log", "--no-shell", "question"],
        &[("GEV_AI_LOG_DIR", &logs)],
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(session_dirs(&logs).len(), 1, "logged ask creates one session");

    // --no-log suppresses recording even under a recording-on profile.
    let output = shell_command(
        &home,
        &["--no-shell", "--no-log", "question"],
        &[("GEV_AI_LOG_DIR", &logs)],
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(session_dirs(&logs).len(), 1, "--no-log adds no session");
}

#[test]
fn quiet_profile_default_and_flags_receipt_log_path_omission() {
    let stub = shell_stub(vec![sse_reply(REPLY), sse_reply(REPLY), sse_reply(REPLY), sse_reply(REPLY)]);
    let home = agent_home("quiet-defaults", &stub);
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("quiet.toml"),
        "provider = \"C2 Fixture\"\nquiet = \"on\"\n",
    )
    .unwrap();
    let logs = home.root.join("quiet-logs");
    let env = [("GEV_AI_LOG_DIR", logs.as_path())];

    // Profile quiet=on: answer + receipt, no announce.
    let output = shell_command(
        &home,
        &["--profile", "quiet", "--no-shell", "--no-log", "question"],
        &env,
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    let err = stderr(&output);
    assert!(err.contains("gev: completed"), "quiet receipt: {err}");
    assert!(!err.contains("C2 Fixture | fixture-model"), "quiet suppresses announce: {err}");
    assert!(!err.contains("· log "), "unrecorded quiet receipt omits log path: {err}");

    // --no-quiet overrides the profile default back to ordinary output.
    let output = shell_command(
        &home,
        &["--profile", "quiet", "--no-shell", "--no-log", "--no-quiet", "question"],
        &env,
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("C2 Fixture | fixture-model"), "announce restored: {err}");
    assert!(!err.contains("gev: completed"), "no quiet receipt: {err}");

    // A recorded quiet ask still names its log path.
    let output = shell_command(
        &home,
        &["--profile", "quiet", "--no-shell", "--log", "question"],
        &env,
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(err.contains("· log "), "recorded quiet receipt names log: {err}");
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn shell_timeout_setting_kills_long_command_and_names_timeout() {
    let command = if cfg!(windows) {
        "powershell -NoProfile -Command \"Start-Sleep -Seconds 5; Add-Content -LiteralPath execution-marker -Value ran\"".to_string()
    } else {
        "sleep 5; echo ran >> execution-marker".to_string()
    };
    let arguments = serde_json::json!({"command": command}).to_string();
    let proposal = native_shell_reply(&[shell_call(0, "call_timeout", &arguments)]);
    let stub = shell_stub(vec![proposal, sse_reply(REPLY)]);
    let home = shell_home(&stub);
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::write(
        profiles.join("short-timeout.toml"),
        "provider = \"C2 Fixture\"\nshell_timeout_seconds = 1\n[capabilities]\nshell = true\n",
    )
    .unwrap();
    let started = std::time::Instant::now();
    let output = shell_command(
        &home,
        &["--profile", "short-timeout", "--no-log", "question"],
        &[],
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{REPLY}\n"));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(4),
        "profile timeout bounded execution: {:?}",
        started.elapsed()
    );
    assert!(
        !home.root.join("work/execution-marker").exists(),
        "the long command was killed by the profile timeout"
    );
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert!(
        bodies[1].to_ascii_lowercase().contains("timed out"),
        "tool observation names the timeout: {}",
        bodies[1]
    );
}

// ---- AGENTS.md injection in pro sessions and session resume ---------------

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn system_message(body: &str) -> String {
    let request: serde_json::Value = serde_json::from_str(body).unwrap();
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "system")
        .and_then(|message| message["content"].as_str())
        .unwrap()
        .to_string()
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn slash(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn pro_injects_agents_md_in_order_announces_and_records_paths_and_sizes() {
    let stub = shell_stub(vec![sse_reply(REPLY)]);
    let home = agent_home("agents-pro", &stub);
    let work = home.root.join("work");
    let sub = work.join("sub");
    std::fs::create_dir_all(work.join(".git")).unwrap();
    std::fs::create_dir_all(&sub).unwrap();
    let root_file = work.join("AGENTS.md");
    let leaf_file = sub.join("AGENTS.md");
    std::fs::write(&root_file, "root instructions").unwrap();
    std::fs::write(&leaf_file, "leaf instructions").unwrap();
    let logs = home.root.join("agents-pro-logs");
    let output = shell_command(
        &home,
        &["pro", "--no-shell", "question"],
        &[("GEV_AI_LOG_DIR", &logs)],
    )
    .current_dir(&sub)
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains("gev: loaded AGENTS.md (2 files, "),
        "announce line names count and size: {err}"
    );
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    let system = system_message(&bodies[0]);
    let root_at = system.find("<agents_md path=\"").expect("delimited block");
    let leaf_at = system
        .rfind("<agents_md path=\"")
        .expect("second delimited block");
    assert!(root_at < leaf_at);
    assert!(system.contains("root instructions"));
    assert!(system.contains("leaf instructions"));
    assert!(system.find("root instructions").unwrap() < system.find("leaf instructions").unwrap());
    let system = system.replace('\\', "/");
    assert!(system.contains(&format!("<agents_md path=\"{}/AGENTS.md\">", slash(&work))));
    assert!(system.contains(&format!("<agents_md path=\"{}/AGENTS.md\">", slash(&sub))));

    // The session_start record holds the loaded paths and byte sizes.
    let dirs = session_dirs(&logs);
    assert_eq!(dirs.len(), 1, "one recorded session");
    let events = std::fs::read_to_string(dirs[0].join("events.jsonl")).unwrap();
    let rows: Vec<serde_json::Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let start = rows
        .iter()
        .find(|row| row["kind"] == "session_start")
        .expect("session_start recorded");
    let recorded = start["agents_md"]["files"].as_array().unwrap();
    assert_eq!(recorded.len(), 2, "{start}");
    assert!(recorded.iter().any(|file| slash(std::path::Path::new(
        file["path"].as_str().unwrap()
    )) == slash(&root_file)
        && file["bytes"] == "root instructions".len()));
    assert!(recorded.iter().any(|file| slash(std::path::Path::new(
        file["path"].as_str().unwrap()
    )) == slash(&leaf_file)
        && file["bytes"] == "leaf instructions".len()));
    assert!(
        !events.contains("root instructions") && !events.contains("leaf instructions"),
        "the record carries paths and sizes, not the content: {events}"
    );
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn one_shot_ask_never_loads_agents_md_even_inside_a_repo() {
    let stub = shell_stub(vec![sse_reply(REPLY)]);
    let home = agent_home("agents-one-shot", &stub);
    let work = home.root.join("work");
    std::fs::create_dir_all(work.join(".git")).unwrap();
    std::fs::write(work.join("AGENTS.md"), "one-shot instructions").unwrap();
    let output = shell_command(&home, &["--no-shell", "--no-log", "question"], &[])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        !stderr(&output).contains("loaded AGENTS.md"),
        "one-shot ask announces nothing: {}",
        stderr(&output)
    );
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    let system = system_message(&bodies[0]);
    assert!(!system.contains("<agents_md"), "{system}");
    assert!(!system.contains("one-shot instructions"), "{system}");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn agents_md_profile_off_loads_nothing_in_pro() {
    let stub = shell_stub(vec![sse_reply(REPLY)]);
    let home = agent_home("agents-profile-off", &stub);
    let profiles = home.ai().parent().unwrap().join("profiles");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join("off.toml"),
        "provider = \"C2 Fixture\"\nagents_md = \"off\"\n[capabilities]\nshell = false\n",
    )
    .unwrap();
    let work = home.root.join("work");
    std::fs::create_dir_all(work.join(".git")).unwrap();
    std::fs::write(work.join("AGENTS.md"), "disabled instructions").unwrap();
    let output = shell_command(
        &home,
        &["pro", "--profile", "off", "--no-log", "question"],
        &[],
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        !stderr(&output).contains("loaded AGENTS.md"),
        "profile off announces nothing: {}",
        stderr(&output)
    );
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    let system = system_message(&bodies[0]);
    assert!(!system.contains("<agents_md"), "{system}");
    assert!(!system.contains("disabled instructions"), "{system}");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn resume_reloads_changed_agents_md_announces_and_records_the_reload() {
    use std::io::Write as _;
    use std::process::Stdio;

    let stub = shell_stub(vec![sse_reply("seed answer"), sse_reply("resume answer")]);
    let home = agent_home("agents-resume", &stub);
    let work = home.root.join("work");
    std::fs::create_dir_all(work.join(".git")).unwrap();
    let agents = work.join("AGENTS.md");
    std::fs::write(&agents, "version one").unwrap();
    let logs = home.root.join("agents-resume-logs");
    let env = [("GEV_AI_LOG_DIR", logs.as_path())];
    let output = home.run_with_env(&["--log", "--no-shell", "seed question"], &env);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        !stderr(&output).contains("loaded AGENTS.md"),
        "one-shot seed ask loads nothing: {}",
        stderr(&output)
    );
    let dirs = session_dirs(&logs);
    assert_eq!(dirs.len(), 1);
    let dir = dirs[0].clone();
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    let id = state["session_id"].as_str().unwrap().to_string();
    let prefix = dir
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .strip_suffix(&format!("-{id}"))
        .unwrap()
        .to_string();

    std::fs::write(&agents, "version two").unwrap();
    let mut child = home
        .command(&["session", "resume", &prefix, "--no-shell"], &env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"follow-up question\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains("gev: loaded AGENTS.md (1 file, "),
        "resume announces the reloaded file: {err}"
    );
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert!(!system_message(&bodies[0]).contains("version one"));
    let resumed_system = system_message(&bodies[1]);
    assert!(resumed_system.contains("version two"), "{resumed_system}");
    assert!(!resumed_system.contains("version one"), "{resumed_system}");
    assert!(
        resumed_system.contains("<agents_md path=\""),
        "{resumed_system}"
    );

    let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let rows: Vec<serde_json::Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let start = rows
        .iter()
        .find(|row| row["kind"] == "session_start")
        .unwrap();
    assert!(
        start.get("agents_md").is_none(),
        "one-shot seed recorded none"
    );
    let reloaded = rows
        .iter()
        .find(|row| row["kind"] == "agents_md_loaded")
        .expect("resume records the reloaded AGENTS.md");
    let files = reloaded["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{reloaded}");
    assert_eq!(files[0]["bytes"], "version two".len());
    assert!(
        slash(std::path::Path::new(files[0]["path"].as_str().unwrap()))
            .ends_with("/work/AGENTS.md")
    );
    assert!(
        !events.contains("version two"),
        "content is not recorded in events"
    );
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn unreadable_agents_md_is_skipped_and_pro_start_succeeds() {
    let stub = shell_stub(vec![sse_reply(REPLY)]);
    let home = agent_home("agents-unreadable", &stub);
    let work = home.root.join("work");
    let sub = work.join("sub");
    std::fs::create_dir_all(work.join(".git")).unwrap();
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(work.join("AGENTS.md"), "valid root").unwrap();
    std::fs::write(sub.join("AGENTS.md"), [0xff, 0xfe, 0x00]).unwrap();
    let output = shell_command(&home, &["pro", "--no-shell", "--no-log", "question"], &[])
        .current_dir(&sub)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains("gev: loaded AGENTS.md (1 file, "),
        "only the readable file is announced: {err}"
    );
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    let system = system_message(&bodies[0]);
    assert!(system.contains("valid root"), "{system}");
    assert_eq!(system.matches("<agents_md path=").count(), 1, "{system}");
    assert_eq!(stub.dropped(), 0);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn quiet_mode_suppresses_the_agents_md_announce_but_keeps_injection() {
    let stub = shell_stub(vec![sse_reply(REPLY)]);
    let home = agent_home("agents-quiet", &stub);
    let work = home.root.join("work");
    std::fs::create_dir_all(work.join(".git")).unwrap();
    std::fs::write(work.join("AGENTS.md"), "quiet instructions").unwrap();
    let output = shell_command(
        &home,
        &["pro", "--quiet", "--no-shell", "--no-log", "question"],
        &[],
    )
    .stdin(std::process::Stdio::null())
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        !err.contains("loaded AGENTS.md"),
        "quiet suppresses the announce: {err}"
    );
    let bodies = stub.bodies();
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    let system = system_message(&bodies[0]);
    assert!(system.contains("quiet instructions"), "{system}");
    assert_eq!(stub.dropped(), 0);
}

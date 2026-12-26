//! Context-management Part 1: segment cadence, checkpoint files/events,
//! outbound note/strip behavior and recording-off directory resolution.

use gev_ai::ailog::{AiLogger, TargetInfo};
use gev_ai::client::{AiConfig, AiProviders, ChatMessage};
use gev_ai::context::system_content;
use gev_ai::session::segments::SOLICITATION_NOTE;
use gev_ai::session::{Outcome, SendOutcome, Session};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn scrub_proxy_env() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for var in [
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "NO_PROXY",
            "no_proxy",
        ] {
            std::env::remove_var(var);
        }
    });
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Stub {
    base_url: String,
    bodies: Arc<Mutex<Vec<Vec<u8>>>>,
    dropped: Arc<AtomicUsize>,
}

impl Drop for Stub {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert_eq!(self.dropped.load(Ordering::SeqCst), 0);
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn sse_response(events: &[serde_json::Value]) -> String {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn reply_one(text: &str) -> String {
    sse_response(&[
        serde_json::json!({"choices": [{"delta": {"content": text}}]}),
        serde_json::json!({"choices": [], "usage": {"prompt_tokens": 10, "completion_tokens": 2}}),
    ])
}

fn start_stub(script: Vec<String>) -> Stub {
    scrub_proxy_env();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let dropped = Arc::new(AtomicUsize::new(0));
    let failures = dropped.clone();
    std::thread::spawn(move || {
        for response in script {
            let (mut stream, _) = listener.accept().expect("stub: accepting a connection");
            let serve = (|| -> std::io::Result<()> {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut body_at = None;
                while body_at.is_none() {
                    let n = stream.read(&mut chunk)?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = find(&buf, b"\r\n\r\n") {
                        body_at = Some(pos + 4);
                    }
                }
                let body_at = body_at.ok_or(std::io::ErrorKind::UnexpectedEof)?;
                let head = String::from_utf8_lossy(&buf[..body_at]).to_string();
                let len: usize = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|value| value.trim().parse().ok())
                    })
                    .unwrap_or(0);
                while buf.len() < body_at + len {
                    let n = stream.read(&mut chunk)?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                if buf.len() < body_at + len {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
                lock_unpoisoned(&seen).push(buf[body_at..body_at + len].to_vec());
                stream.write_all(response.as_bytes())?;
                stream.flush()
            })();
            if serve.is_err() {
                failures.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    Stub {
        base_url: format!("http://{addr}/v1"),
        bodies,
        dropped,
    }
}

struct TempDir(gev_ai::temp::TestDir);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        TempDir(gev_ai::temp::TestDir::new(&format!("gev-context-{tag}")))
    }
}

fn config(dir: &TempDir, base_url: &str) -> AiConfig {
    let path = dir.0.join("ai.toml");
    std::fs::write(
        &path,
        format!("base_url = \"{base_url}\"\nmodel = \"stub/model\"\napi_key_env = \"\"\n"),
    )
    .unwrap();
    AiProviders::load_from(&path).resolve(None, None).unwrap()
}

fn pending(session: &Session, cfg: &AiConfig, question: &str) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::system(system_content(cfg))];
    messages.extend(session.history().iter().filter_map(|m| m.as_chat_message()));
    messages.push(ChatMessage::user(question.to_string()));
    messages
}

fn target() -> TargetInfo {
    TargetInfo {
        kind: "document",
        ranges: Vec::new(),
        breadcrumb: String::new(),
    }
}

fn send(session: &mut Session, cfg: &AiConfig, question: &str) -> SendOutcome {
    let messages = pending(session, cfg, question);
    session.send(question, messages, &target())
}

fn wait_turn_end(session: &mut Session) -> Vec<Outcome> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut all = Vec::new();
    loop {
        let batch = session.poll();
        let ended = batch.iter().any(|o| matches!(o, Outcome::TurnEnded));
        all.extend(batch);
        if ended {
            return all;
        }
        assert!(
            Instant::now() < deadline,
            "turn did not end; outcomes: {all:?}"
        );
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn checkpoint_of(outcomes: &[Outcome]) -> Option<(u64, u64, Option<String>)> {
    outcomes.iter().find_map(|outcome| match outcome {
        Outcome::Checkpoint {
            first_round,
            last_round,
            text,
        } => Some((*first_round, *last_round, text.clone())),
        _ => None,
    })
}

fn events(logger: &AiLogger) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(logger.session_dir().join("events.jsonl")).unwrap();
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn two_boundaries_arm_only_selected_requests_write_files_and_strip_later_messages() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("two-boundaries");
    let mut script = Vec::new();
    for round in 1..=11 {
        let reply = match round {
            1 => "plain one\ncheckpoint\nordinary prose checkpoint".to_string(),
            5 => "boundary one\ncheckpoint\nFinished segment one. Next step two.".to_string(),
            10 => "boundary two\ncheckpoint\nFinished segment two. Next step three.".to_string(),
            _ => format!("answer {round}"),
        };
        script.push(reply_one(&reply));
    }
    let stub = start_stub(script);
    let cfg = config(&tmp, &stub.base_url);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();

    for round in 1..=11 {
        let question = format!("question {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        match round {
            5 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    1,
                    5,
                    Some("Finished segment one. Next step two.".to_string())
                ))
            ),
            10 => assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    6,
                    10,
                    Some("Finished segment two. Next step three.".to_string())
                ))
            ),
            _ => assert_eq!(checkpoint_of(&outcomes), None),
        }
    }

    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 11);
    let requests: Vec<serde_json::Value> = bodies
        .iter()
        .map(|body| serde_json::from_slice(body).unwrap())
        .collect();
    for (index, request) in requests.iter().enumerate() {
        let armed = index == 4 || index == 9;
        let messages = request["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        if armed {
            assert_eq!(last["role"], "user");
            assert_eq!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        } else {
            assert_ne!(last["content"], SOLICITATION_NOTE, "request {}", index + 1);
        }
        let note_count = messages
            .iter()
            .filter(|message| message["content"] == SOLICITATION_NOTE)
            .count();
        assert_eq!(
            note_count,
            usize::from(armed),
            "note appears exactly in armed request {}",
            index + 1
        );
    }
    // Request 6 re-sends boundary assistant message from round 5, stripped;
    // the non-armed round-1 checkpoint prose stays untouched.
    let sixth = requests[5]["messages"].as_array().unwrap();
    assert_eq!(sixth[2]["content"], "plain one\ncheckpoint\nordinary prose checkpoint");
    assert_eq!(sixth[10]["content"], "boundary one");
    assert!(!sixth[10]["content"].as_str().unwrap().contains("checkpoint"));
    // Request 11 re-sends boundary assistant message from round 10, stripped.
    let eleventh = requests[10]["messages"].as_array().unwrap();
    assert_eq!(eleventh[2]["content"], "plain one\ncheckpoint\nordinary prose checkpoint");
    assert_eq!(eleventh[10]["content"], "boundary one");
    assert_eq!(eleventh[20]["content"], "boundary two");
    drop(bodies);

    let segments_dir = logger.session_dir().join("segments");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&segments_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    assert_eq!(files.len(), 2, "{files:?}");
    let first_file = files
        .iter()
        .find(|path| path.file_name().unwrap().to_string_lossy().contains("Finished-segment-one"))
        .expect("first segment file");
    let second_file = files
        .iter()
        .find(|path| path.file_name().unwrap().to_string_lossy().contains("Finished-segment-two"))
        .expect("second segment file");
    let first_text = std::fs::read_to_string(first_file).unwrap();
    let second_text = std::fs::read_to_string(second_file).unwrap();
    assert!(first_text.starts_with(&format!(
        "[rounds 1–5 · saved at {}]\nFinished segment one. Next step two.\n",
        first_file.display()
    )));
    assert!(first_text.contains("## Conversation"));
    assert!(first_text.contains("## Executions"));
    assert!(first_text.contains("question 1"));
    assert!(first_text.contains("plain one\ncheckpoint\nordinary prose checkpoint"));
    assert!(first_text.contains("boundary one\ncheckpoint\nFinished segment one. Next step two."));
    assert!(second_text.starts_with(&format!(
        "[rounds 6–10 · saved at {}]\nFinished segment two. Next step three.\n",
        second_file.display()
    )));
    assert!(second_text.contains("question 6"));
    assert!(second_text.contains("boundary two\ncheckpoint\nFinished segment two. Next step three."));

    let rows = events(&logger);
    let checkpoints: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "checkpoint")
        .collect();
    assert_eq!(checkpoints.len(), 2, "{rows:?}");
    assert_eq!(checkpoints[0]["segment"], 1);
    assert_eq!(checkpoints[0]["first_round"], 1);
    assert_eq!(checkpoints[0]["last_round"], 5);
    assert_eq!(
        checkpoints[0]["text"],
        "Finished segment one. Next step two."
    );
    assert_eq!(
        checkpoints[0]["path"],
        first_file.display().to_string()
    );
    assert!(checkpoints[0]["error"].is_null());
    assert_eq!(
        checkpoints[0]["bytes"].as_u64().unwrap() as usize,
        first_text.len()
    );
    assert_eq!(checkpoints[1]["segment"], 2);
    assert_eq!(checkpoints[1]["first_round"], 6);
    assert_eq!(checkpoints[1]["last_round"], 10);
    assert_eq!(
        checkpoints[1]["text"],
        "Finished segment two. Next step three."
    );
    assert_eq!(
        checkpoints[1]["path"],
        second_file.display().to_string()
    );
    assert_eq!(
        checkpoints[1]["bytes"].as_u64().unwrap() as usize,
        second_text.len()
    );
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl EnvGuard {
    fn set(pairs: &[(&'static str, PathBuf)]) -> Self {
        let mut saved = Vec::new();
        for (name, value) in pairs {
            saved.push((*name, std::env::var_os(name)));
            std::env::set_var(name, value);
        }
        Self { saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (name, value) in self.saved.drain(..) {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

#[test]
fn recording_off_uses_the_same_session_directory_stamp_scheme() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("recording-off");
    let home = tmp.0.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let _env = EnvGuard::set(&[("HOME", home.clone()), ("USERPROFILE", home.clone())]);
    let mut script = Vec::new();
    for round in 1..=5 {
        let reply = if round == 5 {
            "checkpoint off\ncheckpoint\nOff session done. Next.".to_string()
        } else {
            format!("off answer {round}")
        };
        script.push(reply_one(&reply));
    }
    let stub = start_stub(script);
    let cfg = config(&tmp, &stub.base_url);
    let id = "rec-off-seg-id";
    let mut session = Session::with_id(id.to_string());
    session.set_config(cfg.clone());
    for round in 1..=5 {
        let question = format!("off q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        let outcomes = wait_turn_end(&mut session);
        if round == 5 {
            assert_eq!(
                checkpoint_of(&outcomes),
                Some((
                    1,
                    5,
                    Some("Off session done. Next.".to_string())
                ))
            );
        }
    }
    let sessions = home.join(".gev").join("sessions");
    let dirs: Vec<PathBuf> = std::fs::read_dir(&sessions)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    let name = dirs[0].file_name().unwrap().to_string_lossy().to_string();
    assert!(name.ends_with(&format!("-{id}")), "{name}");
    let stamp = &name[..name.len() - id.len() - 1];
    assert_eq!(stamp.len(), 15, "{stamp}");
    assert_eq!(stamp.as_bytes()[8], b'-', "{stamp}");
    assert!(stamp[..8].bytes().all(|b| b.is_ascii_digit()), "{stamp}");
    assert!(stamp[9..].bytes().all(|b| b.is_ascii_digit()), "{stamp}");
    let segments = dirs[0].join("segments");
    let files: Vec<_> = std::fs::read_dir(&segments)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0]
        .file_name()
        .unwrap()
        .to_string_lossy()
        .contains("_Off-session-done.md"));
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.starts_with("[rounds 1–5 · saved at "));
}

#[test]
fn failed_segment_write_keeps_close_and_records_error_event() {
    let _guard = lock_unpoisoned(&ENV_LOCK);
    let tmp = TempDir::new("write-failure");
    let mut script = Vec::new();
    for round in 1..=5 {
        let reply = if round == 5 {
            "still closes\ncheckpoint\nWrite fails but close stays. Next.".to_string()
        } else {
            format!("answer {round}")
        };
        script.push(reply_one(&reply));
    }
    let stub = start_stub(script);
    let cfg = config(&tmp, &stub.base_url);
    let logger = AiLogger::create(&tmp.0.join("logs")).unwrap();
    let mut session = Session::new();
    session.set_config(cfg.clone());
    session.attach_logger(logger.clone()).unwrap();
    // Make the lazy segments directory creation fail.
    std::fs::write(logger.session_dir().join("segments"), b"not a directory").unwrap();
    let mut last = Vec::new();
    for round in 1..=5 {
        let question = format!("failure q {round}");
        assert_eq!(send(&mut session, &cfg, &question), SendOutcome::Dispatched);
        last = wait_turn_end(&mut session);
    }
    assert_eq!(
        checkpoint_of(&last),
        Some((
            1,
            5,
            Some("Write fails but close stays. Next.".to_string())
        ))
    );
    let rows = events(&logger);
    let checkpoint = rows
        .iter()
        .find(|row| row["kind"] == "checkpoint")
        .expect("checkpoint event");
    assert_eq!(checkpoint["segment"], 1);
    assert!(checkpoint["path"].is_null());
    assert!(checkpoint["error"].as_str().is_some());
    assert_eq!(checkpoint["bytes"], 0);
    assert_eq!(
        checkpoint["text"],
        "Write fails but close stays. Next."
    );
}

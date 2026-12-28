//! Subsequent native retrieval, defaults, and real shell inputs.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

fn start_handler_stub(
    expected: usize,
    handler: impl Fn(usize, &[u8]) -> String + Send + 'static,
) -> Stub {
    scrub_proxy_env();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let dropped = Arc::new(AtomicUsize::new(0));
    let failures = dropped.clone();
    std::thread::spawn(move || {
        for index in 0..expected {
            let (mut stream, _) = listener.accept().expect("handler stub accept");
            let body = (|| -> std::io::Result<Vec<u8>> {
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
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse().ok())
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
                Ok(buf[body_at..body_at + len].to_vec())
            })();
            let body = match body {
                Ok(body) => body,
                Err(_) => {
                    failures.fetch_add(1, Ordering::SeqCst);
                    continue;
                }
            };
            lock_unpoisoned(&seen).push(body.clone());
            let response = handler(index, &body);
            if stream.write_all(response.as_bytes()).is_err() || stream.flush().is_err() {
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

#[cfg(unix)]
fn shell_quote_single(path: &Path) -> String {
    let text = path.to_str().expect("UTF-8 runtime path");
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn nt1_step4_subsequent_native_shell_call_retrieves_advertised_omitted_output() {
    let retrieve_lines = (20usize, 25usize);
    let stub = start_handler_stub(3, move |index, body| match index {
        0 => {
            #[cfg(unix)]
            let command = "i=1; while [ \"$i\" -le 60 ]; do printf 'line-%03d\\n' \"$i\"; i=$((i + 1)); done";
            #[cfg(windows)]
            let command = "1..60 | ForEach-Object { 'line-{0:D3}' -f $_ }";
            reply_shell(&shell_json(command, None, None))
        }
        1 => {
            let request: serde_json::Value = serde_json::from_slice(body).unwrap();
            let tool = request["messages"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .find(|m| m["role"] == "tool")
                .expect("first tool result");
            let content = tool["content"].as_str().unwrap();
            assert!(content.contains("[output artifact: "), "{content}");
            assert!(content.contains("available lines: 1-60"), "{content}");
            assert!(!content.contains("line-020"), "inline omitted middle: {content}");
            let path_text = content
                .split("[output artifact: ")
                .nth(1)
                .unwrap()
                .split(';')
                .next()
                .unwrap();
            let path = PathBuf::from(path_text);
            assert!(path.is_absolute() && path.exists(), "{path:?}");
            #[cfg(unix)]
            let command = format!(
                "sed -n '{},{}p' {}",
                retrieve_lines.0,
                retrieve_lines.1,
                shell_quote_single(&path)
            );
            #[cfg(windows)]
            let command = {
                let text = path.to_str().unwrap().replace('\'', "''");
                format!(
                    "Get-Content -LiteralPath '{}' | Select-Object -Skip {} -First {}",
                    text,
                    retrieve_lines.0 - 1,
                    retrieve_lines.1 - retrieve_lines.0 + 1
                )
            };
            reply_shell(&shell_json(&command, None, None))
        }
        _ => reply_one("retrieved and done"),
    });
    let tmp = TempDir::new("step4-retrieve");
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.max_inline_output_bytes = 4096;
    cfg.max_inline_output_lines = 12;
    #[cfg(unix)]
    let (scope, executor): (ExecScope, Arc<dyn ShellExecutor>) = {
        use gev_ai::exec::{ExecDialect, ResolvedShell};
        use gev_ai::exec::unix_shell::UnixShellExecutor;
        let scope = ExecScope::new(
            std::env::current_dir().unwrap(),
            ResolvedShell {
                dialect: ExecDialect::Sh,
                executable: PathBuf::from("/bin/sh"),
            },
            vec![(OsString::from("PATH"), OsString::from("/usr/bin:/bin"))],
        );
        (scope, Arc::new(UnixShellExecutor::new()))
    };
    #[cfg(windows)]
    let (scope, executor): (ExecScope, Arc<dyn ShellExecutor>) = {
        use gev_ai::exec::windows_shell::{resolve_windows_shell, ShellSelection};
        use gev_ai::exec::WindowsShellExecutor;
        let shell = resolve_windows_shell(
            ShellSelection::Explicit("pwsh"),
            &std::env::vars_os().collect::<Vec<_>>(),
        )
        .unwrap();
        let scope = ExecScope::new(
            tmp.0.path().to_path_buf(),
            shell,
            vec![(
                OsString::from("SystemRoot"),
                std::env::var_os("SystemRoot").unwrap(),
            )],
        );
        (scope, Arc::new(WindowsShellExecutor::new()))
    };
    let mut session = shell_session(&cfg, scope, None, Some(executor));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(
        outcomes.iter().any(|o| matches!(
            o,
            Outcome::AnswerCompleted { disposition: AnswerDisposition::Final, .. }
        )),
        "{outcomes:?}"
    );
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 3);
    let follow_body: serde_json::Value = serde_json::from_slice(&bodies[2]).unwrap();
    let tool_results: Vec<&str> = follow_body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .filter_map(|m| m["content"].as_str())
        .collect();
    assert_eq!(tool_results.len(), 2);
    assert!(tool_results[0].contains("[output artifact: "), "{}", tool_results[0]);
    for line in retrieve_lines.0..=retrieve_lines.1 {
        let needle = format!("line-{line:03}");
        assert!(
            tool_results[1].contains(&needle),
            "retrieved tool result missing {needle}: {}",
            tool_results[1]
        );
    }
    assert!(!tool_results[1].contains("line-001"));
}

#[test]
fn default_timeout_is_300_seconds() {
    let tmp = TempDir::new("default-timeout");
    let stub = start_stub(vec![
        reply_shell(&shell_json("echo hi", None, None)),
        reply_one("done"),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(mock.clone()));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let _ = wait_turn_end(&mut session);
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].timeout, Duration::from_secs(300));
    assert!(!requests[0].timeout_clamped);
}

#[cfg(any(unix, windows))]
#[test]
fn shell_hands_model_inputs_to_the_os() {
    let tmp = TempDir::new("r3-real-shell");
    let outside = TempDir::new("r3-outside");
    let marker = outside.0.path().join("outside-marker.txt");
    if marker.exists() {
        std::fs::remove_file(&marker).unwrap();
    }
    #[cfg(unix)]
    let env_command = "printf '%s' \"$KEEP\"";
    #[cfg(windows)]
    let env_command = "Write-Output $env:KEEP";
    let batch = tool_reply(
        &[
            native_call(0, "empty", &shell_json("", None, None)),
            native_call(1, "missing", &shell_json("exit 0", Some("missing-cwd-dir"), None)),
            native_call(
                2,
                "outside",
                &shell_json(
                    "echo outside > outside-marker.txt",
                    Some(outside.0.path().to_str().unwrap()),
                    None,
                ),
            ),
            native_call(3, "env", &shell_json(env_command, None, None)),
        ],
        "",
        (10, 2),
    );
    let stub = start_stub(vec![batch, reply_one("done")]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mut env: Vec<(OsString, OsString)> = vec![
        (OsString::from("KEEP"), OsString::from("kept")),
        (OsString::from(""), OsString::from("dropped")),
        (OsString::from("BAD=NAME"), OsString::from("dropped")),
        (OsString::from("NUL_VALUE"), OsString::from("a\0b")),
    ];
    #[cfg(unix)]
    let (shell, executor): (ResolvedShell, Arc<dyn ShellExecutor>) = {
        use gev_ai::exec::unix_shell::{resolve_unix_shell, ShellSelection, UnixShellExecutor};
        env.push((OsString::from("PATH"), OsString::from("/usr/bin:/bin")));
        let shell = resolve_unix_shell(
            ShellSelection::Auto,
            &std::env::vars_os().collect::<Vec<_>>(),
        )
        .unwrap();
        (shell, Arc::new(UnixShellExecutor::new()))
    };
    #[cfg(windows)]
    let (shell, executor): (ResolvedShell, Arc<dyn ShellExecutor>) = {
        use gev_ai::exec::windows_shell::{resolve_windows_shell, ShellSelection};
        use gev_ai::exec::WindowsShellExecutor;
        env.push((
            OsString::from("SystemRoot"),
            std::env::var_os("SystemRoot").unwrap(),
        ));
        let shell = resolve_windows_shell(
            ShellSelection::Explicit("pwsh"),
            &std::env::vars_os().collect::<Vec<_>>(),
        )
        .unwrap();
        (shell, Arc::new(WindowsShellExecutor::new()))
    };
    let scope = ExecScope::new(tmp.0.path().to_path_buf(), shell, env);
    let mut session = shell_session(&cfg, scope, None, Some(executor));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let results: std::collections::HashMap<_, _> = outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::ExecutionCompleted { execution_id, result } => Some((*execution_id, result.clone())),
            _ => None,
        })
        .collect();
    // The nonexistent-cwd call is refused before spawn with the
    // fault named; the other three reach the shell layer.
    assert_eq!(results.len(), 3, "three calls reach the shell layer: {outcomes:?}");
    assert!(outcomes
        .iter()
        .any(|outcome| matches!(outcome, Outcome::ExecutionRefused { .. })));
    assert_eq!(results[&ExecutionId(1)].outcome, "exited");
    assert_eq!(results[&ExecutionId(1)].exit_code, Some(0));
    assert_eq!(results[&ExecutionId(3)].outcome, "exited");
    assert_eq!(results[&ExecutionId(3)].exit_code, Some(0));
    assert_eq!(results[&ExecutionId(4)].outcome, "exited");
    assert_eq!(results[&ExecutionId(4)].exit_code, Some(0));
    assert!(marker.exists(), "cwd outside invocation directory executed");
    let obs = observations(&session);
    assert!(obs.iter().any(|text| text.contains("kept")), "{obs:?}");
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 2);
    let follow: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
    let tools: Vec<&str> = follow["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert_eq!(tools.len(), 4, "{tools:?}");
    assert!(
        tools[1].contains("does not exist") && tools[1].contains("Omit cwd"),
        "nonexistent cwd is refused instructively: {}",
        tools[1]
    );
    assert!(tools[3].contains("kept"), "{}", tools[3]);
}

#[test]
fn nt1_step4_default_limits_trigger_overflow_and_raw_escaped_credential_in_file() {
    // Default limits: 2,000 lines / 50 KiB. A 2,100-line output spills and
    // the inline result stays within the default bounds.
    {
        let tmp = TempDir::new("step4-default-lines");
        let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
        let cfg = config(&tmp, &stub.base_url, true);
        assert_eq!(cfg.max_inline_output_bytes, 51_200);
        assert_eq!(cfg.max_inline_output_lines, 2_000);
        let text = (1..=2_100).map(|n| format!("row-{n}\n")).collect::<String>();
        let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(exec));
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let obs = observations(&session);
        assert_eq!(obs.len(), 1, "{obs:?}");
        assert!(obs[0].len() <= 51_200, "inline bytes {}", obs[0].len());
        assert!(obs[0].lines().count() <= 2_000, "inline lines {}", obs[0].lines().count());
        let path = artifact_path_from(obs[0]).expect("artifact from default line overflow");
        let persisted = std::fs::read_to_string(&path).unwrap();
        assert_eq!(persisted, text);
        assert!(obs[0].contains("available lines: 1-2100"), "{}", obs[0]);
    }
    // Escaped credential-shaped text is persisted raw across chunks.
    {
        let tmp = TempDir::new("step4-escaped-secret");
        let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.max_inline_output_bytes = 4096;
        cfg.max_inline_output_lines = 6;
        let secret = "raw\nsecret-line";
        let escaped = "raw\\nsecret-line";
        let mut text = String::new();
        for i in 0..30 {
            text.push_str(if i == 12 { escaped } else { "ordinary-line" });
            text.push('\n');
        }
        // Feed narrow chunks so the native and escaped spellings span chunks.
        let chunks: Vec<&str> = (0..text.len())
            .step_by(3)
            .map(|at| &text[at..(at + 3).min(text.len())])
            .collect();
        let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &chunks));
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(exec));
        session.add_secret(Some(secret));
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let obs = observations(&session);
        assert_eq!(obs.len(), 1, "{obs:?}");
        let path = artifact_path_from(obs[0]).expect("artifact");
        let persisted = std::fs::read_to_string(&path).unwrap();
        assert!(persisted.contains(escaped), "raw escaped credential text persisted");
        assert!(persisted.contains("secret-line"));
        assert!(!persisted.contains("[redacted]"));
        assert!(!obs[0].contains("[redacted]"));
    }
}

#[test]
fn nt1_step4_small_inline_budget_keeps_artifact_reference_and_short_secret_raw() {
    {
        let tmp = TempDir::new("step4-small-budget");
        let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.max_inline_output_bytes = 350;
        cfg.max_inline_output_lines = 1;
        let text = file_lines(30);
        let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
        let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, Some(exec));
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let content = session
            .history()
            .iter()
            .find_map(|m| match m {
                gev_ai::client::Message::ToolResults(results) => {
                    Some(results[0].bounded_text.clone())
                }
                _ => None,
            })
            .expect("tool result");
        assert!(content.len() <= 350, "{} bytes: {}", content.len(), content);
        assert_eq!(content.lines().count(), 1, "{}", content);
        let path = artifact_path_from(&content).expect("compact artifact reference");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(content.contains("available lines: 1-30"), "{}", content);
    }
    {
        let tmp = TempDir::new("step4-short-secret");
        let stub = start_stub(vec![reply_shell(&shell_json("echo big", None, None)), reply_one("done")]);
        let mut cfg = config(&tmp, &stub.base_url, true);
        cfg.max_inline_output_bytes = 4096;
        cfg.max_inline_output_lines = 6;
        let logger = make_logger(&tmp);
        let text = file_lines(30);
        let exec = CollectorExecutor::new(output_script(ExecOutcome::Exited(0), &[&text]));
        let mut session = shell_session(
            &cfg,
            scope(&tmp, shell_file(&tmp)),
            Some(logger.clone()),
            Some(exec),
        );
        session.add_secret(Some("a"));
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
        let obs = observations(&session);
        assert_eq!(obs.len(), 1, "{obs:?}");
        let path = artifact_path_from(obs[0]).expect("artifact reference retained");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(!obs[0].contains("[redacted]"), "{}", obs[0]);
        let _ = &logger;
    }
}

//! Real Windows dispatch probes through the shell harness.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

// Real Windows dispatch through the same provider/dispatch harness.
#[cfg(windows)]
mod se2b3 {
    use super::*;
    use gev_ai::exec::windows_shell::{resolve_windows_shell, ShellSelection};
    use gev_ai::exec::WindowsShellExecutor;

    fn native_scope(dir: &TempDir) -> ExecScope {
        let shell = resolve_windows_shell(
            ShellSelection::Explicit("pwsh"),
            &std::env::vars_os().collect::<Vec<_>>(),
        )
        .unwrap();
        ExecScope::new(
            dir.0.path().to_path_buf(),
            shell,
            vec![
                ("SystemRoot".into(), std::env::var_os("SystemRoot").unwrap()),
                ("SESSION_VALUE".into(), "native-secret".into()),
                ("REMOVE_ME".into(), "credential".into()),
            ],
        )
        .with_credential_var("remove_me")
    }

    #[test]
    fn direct_dispatch_and_terminal_delivery_preserves_exit_bits() {
        let dir = TempDir::new("native-dispatch");
        let commands = [0u32, 259, 0x8000_0000, u32::MAX].map(|bits| {
            format!(
                "'result:' + $env:SESSION_VALUE + $env:REMOVE_ME; exit {}",
                bits as i32
            )
        });
        let mut responses = vec![];
        responses.extend(
            commands
                .iter()
                .map(|cmd| reply_shell(&shell_json(cmd, None, None))),
        );
        responses.push(reply_one("done"));
        let stub = start_stub(responses);
        let cfg = config(&dir, &stub.base_url, true);
        let logger = make_logger(&dir);
        let executor = Arc::new(WindowsShellExecutor::new());
        let mut session = shell_session(
            &cfg,
            native_scope(&dir),
            Some(logger.clone()),
            Some(executor),
        );
        session.add_secret(Some("native-secret"));
        assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
        let mut completed = vec![];
        for cmd in commands {
            let (outcomes, id, view) = wait_dispatch(&mut session);
            completed.extend(outcomes);
            assert_eq!(view.command.text, cmd);
            assert_eq!(view.dialect, ExecDialect::PowerShell7);
            assert_eq!(view.cwd.text, dir.0.path().to_str().unwrap());
            assert!(!format!("{view:?}").contains("native-secret"));
            assert_eq!(id, view.execution_id);
        }
        completed.extend(wait_turn_end(&mut session));
        completed.extend(session.poll());
        let codes: Vec<_> = completed
            .iter()
            .filter_map(|o| match o {
                Outcome::ExecutionCompleted { result, .. } => {
                    assert_eq!(result.outcome, "exited");
                    assert_eq!(result.signal, None);
                    assert_eq!(result.cleanup, "complete");
                    Some(result.exit_code.unwrap())
                }
                _ => None,
            })
            .collect();
        assert_eq!(codes, [0, 259, i32::MIN, -1]);
        let output = observations(&session);
        assert_eq!(output.len(), 4);
        assert!(output
            .iter()
            .all(|o| o.contains("result:native-secret") && !o.contains("credential") && !o.contains("[redacted]")));
        let records = events(&logger);
        assert_eq!(events_of(&records, "execution_start").len(), 4);
        assert_eq!(events_of(&records, "execution_end").len(), 4);
        assert!(!format!("{records:?}").contains("native-secret"));
        assert!(lock_unpoisoned(&stub.bodies)
            .iter()
            .any(|body| String::from_utf8_lossy(body).contains("result:native-secret")));
    }

    #[test]
    fn live_progress_cancel_timeout_and_joiner_transfers() {
        let executor = Arc::new(WindowsShellExecutor::new());
        for action in ["cancel", "reset", "turn", "drop", "timeout"] {
            let dir = TempDir::new(action);
            let command = "$env:SESSION_VALUE + ('x' * 6000); Start-Sleep 30";
            let mut responses = vec![reply_shell(&shell_json(
                command,
                None,
                Some(if action == "timeout" { 3 } else { 20 }),
            ))];
            let normal_delivery = matches!(action, "cancel" | "timeout");
            if normal_delivery {
                responses.push(reply_one("done"));
            }
            let stub = start_stub(responses);
            let cfg = config(&dir, &stub.base_url, true);
            let log = make_logger(&dir);
            let mut session = shell_session(
                &cfg,
                native_scope(&dir),
                Some(log.clone()),
                Some(executor.clone()),
            );
            let snapshots = Arc::new(Mutex::new(vec![]));
            session
                .attach_execution_sink(Arc::new(RecordingSink {
                    snapshots: snapshots.clone(),
                }))
                .unwrap();
            session.add_secret(Some("native-secret"));
            assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
            let (_, id, _) = wait_dispatch(&mut session);
            wait_until("live redacted progress", Duration::from_secs(10), || {
                session.poll();
                !lock_unpoisoned(&snapshots).is_empty()
            });
            assert!(lock_unpoisoned(&snapshots)
                .iter()
                .all(|s| s.starts_with("native-secret") && !s.contains("[redacted]")));
            assert_eq!(
                send(&mut session, &cfg, "blocked"),
                SendOutcome::Refused(Refusal::ExecutionActive)
            );
            let expected = if action == "timeout" {
                "timed_out"
            } else {
                "cancelled"
            };
            if normal_delivery {
                if action == "cancel" {
                    assert!(session.cancel_execution(id));
                }
                let outcomes = wait_turn_end(&mut session);
                let results: Vec<_> = outcomes
                    .iter()
                    .filter_map(|o| match o {
                        Outcome::ExecutionCompleted { result, .. } => Some(result),
                        _ => None,
                    })
                    .collect();
                assert_eq!(results.len(), 1);
                assert_eq!(results[0].outcome, expected);
                assert_eq!(results[0].cleanup, "complete");
                assert!(results[0].raw_bytes_observed >= 6000);
                assert!(!session.cancel_execution(id));
            } else if action == "drop" {
                drop(session);
            } else {
                if action == "reset" {
                    session.reset();
                } else {
                    session.cancel();
                }
                wait_until("watch release", Duration::from_secs(10), || {
                    session.attach_executor(executor.clone()).is_ok()
                });
            }
            wait_until("joined terminal record", Duration::from_secs(10), || {
                !events_of(&events(&log), "execution_end").is_empty()
            });
            let records = events(&log);
            let ends = events_of(&records, "execution_end");
            assert_eq!(ends.len(), 1);
            assert_eq!(ends[0]["outcome"], expected);
            assert_eq!(ends[0]["cleanup"], "complete");
        }
    }
}

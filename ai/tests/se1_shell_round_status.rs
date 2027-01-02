//! Round-status timing: periodic active-time and wall-clock snapshots sampled
//! at round boundaries and shared by the model context, the transcript and
//! the host.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

use gev_ai::client::{
    AuthMethod, CredentialEnvelope, CredentialError, CredentialStore, StoreError,
};
use gev_ai::session::round_status::RoundStatus;
use gev_ai::session::state::read_state;

fn statuses(outcomes: &[Outcome]) -> Vec<RoundStatus> {
    outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::RoundStatus(status) => Some(status.clone()),
            _ => None,
        })
        .collect()
}

fn with_active_time(cfg: &mut AiConfig, enabled: bool, rounds: u64) {
    cfg.session_active_time = enabled;
    cfg.session_active_time_rounds = rounds;
}

fn with_wall_clock(cfg: &mut AiConfig, enabled: bool, rounds: u64) {
    cfg.wall_clock_timestamp = enabled;
    cfg.wall_clock_timestamp_rounds = rounds;
}

/// The system message of one recorded request body.
fn system_message(body: &[u8]) -> String {
    let value: serde_json::Value = serde_json::from_slice(body).unwrap();
    value["messages"][0]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn disabled_timing_settings_produce_no_round_status_and_no_injection() {
    let tmp = TempDir::new("status-off");
    let stub = start_stub(vec![reply_one("done")]);
    let cfg = config(&tmp, &stub.base_url, false);
    assert!(!cfg.session_active_time && !cfg.wall_clock_timestamp);
    let mut session = shell_session(&cfg, scope(&tmp, shell_file(&tmp)), None, None);
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    assert!(statuses(&outcomes).is_empty(), "{outcomes:?}");
    assert!(session.round_status().is_none());
    // Still counted: the session-wide round number advances regardless.
    assert_eq!(session.session_round(), 1);
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 1);
    let system = system_message(&bodies[0]);
    assert!(!system.contains("gev_harness_status"), "{system}");
    assert!(!system.contains("Active time"), "{system}");
}

#[test]
fn every_round_interval_reports_both_fields_in_one_update() {
    let tmp = TempDir::new("status-every-round");
    let stub = start_stub(vec![
        tool_reply(
            &[native_call(0, "a", &shell_json("echo a", None, None))],
            "",
            (10, 2),
        ),
        reply_one("done"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    with_active_time(&mut cfg, true, 1);
    with_wall_clock(&mut cfg, true, 1);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let sampled = statuses(&outcomes);
    // Interval 1 = every round: one update per provider round, in order.
    assert_eq!(sampled.len(), 2, "{outcomes:?}");
    assert_eq!(sampled[0].round, 1);
    assert_eq!(sampled[1].round, 2);
    for status in &sampled {
        assert!(status.active_ms.is_some(), "{status:?}");
        let stamp = status.timestamp.as_deref().expect("timestamp");
        assert_eq!(stamp.len(), 26, "{stamp}");
        assert!(stamp.contains(':'), "{stamp}");
    }
    // Both fields coincide in one update: the combined line, not two lines.
    let line = sampled[0].summary_line();
    assert!(line.starts_with("Active: "), "{line}");
    assert!(line.contains(" · "), "{line}");
    assert_eq!(line.matches(" · ").count(), 1, "{line}");

    // The same sample reaches the model context of its own request.
    let bodies = lock_unpoisoned(&stub.bodies);
    assert_eq!(bodies.len(), 2);
    for (body, status) in bodies.iter().zip(&sampled) {
        let system = system_message(body);
        assert!(system.contains("<gev_harness_status>"), "{system}");
        assert!(system.contains("not user input"), "{system}");
        assert!(
            system.contains(&format!("Active time: {}", gev_ai::session::round_status::compact_duration(status.active_ms.unwrap()))),
            "{system}"
        );
        assert!(
            system.contains(&format!("Timestamp: {}", status.timestamp.as_deref().unwrap())),
            "{system}"
        );
    }
}

#[test]
fn independent_intervals_report_only_the_due_field() {
    let tmp = TempDir::new("status-intervals");
    // Three rounds in one turn: a tool batch, then a text nudge path is not
    // needed — a second batch round then the final answer.
    let stub = start_stub(vec![
        tool_reply(
            &[native_call(0, "a", &shell_json("echo a", None, None))],
            "",
            (10, 2),
        ),
        tool_reply(
            &[native_call(0, "b", &shell_json("echo b", None, None))],
            "",
            (10, 2),
        ),
        reply_one("done"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    with_active_time(&mut cfg, true, 2); // rounds 2, 4, ...
    with_wall_clock(&mut cfg, false, 1); // disabled
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let sampled = statuses(&outcomes);
    assert_eq!(sampled.len(), 1, "{outcomes:?}");
    assert_eq!(sampled[0].round, 2);
    assert!(sampled[0].active_ms.is_some());
    assert!(sampled[0].timestamp.is_none());
    assert_eq!(sampled[0].summary_line().matches(" · ").count(), 0);
    // The disabled field never reaches the wire, in any round.
    let bodies = lock_unpoisoned(&stub.bodies);
    for body in bodies.iter() {
        let system = system_message(body);
        assert!(!system.contains("Timestamp:"), "{system}");
    }
    // Only the due round carries the harness block.
    assert!(!system_message(&bodies[0]).contains("gev_harness_status"));
    assert!(system_message(&bodies[1]).contains("Active time: "));
    assert!(!system_message(&bodies[2]).contains("gev_harness_status"));
}

#[test]
fn wall_clock_only_interval_and_odd_intervals_report_on_their_rounds() {
    let tmp = TempDir::new("status-clock-only");
    let stub = start_stub(vec![
        tool_reply(
            &[native_call(0, "a", &shell_json("echo a", None, None))],
            "",
            (10, 2),
        ),
        tool_reply(
            &[native_call(0, "b", &shell_json("echo b", None, None))],
            "",
            (10, 2),
        ),
        reply_one("done"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    with_active_time(&mut cfg, false, 1);
    with_wall_clock(&mut cfg, true, 3); // only round 3 is due in this turn
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let sampled = statuses(&outcomes);
    assert_eq!(sampled.len(), 1, "{outcomes:?}");
    assert_eq!(sampled[0].round, 3);
    assert!(sampled[0].active_ms.is_none());
    let stamp = sampled[0].timestamp.as_deref().unwrap();
    assert_eq!(sampled[0].summary_line(), stamp);
    // Active time disabled: the summary still carries the session total, but
    // no active-time status ever reaches the model context.
    let bodies = lock_unpoisoned(&stub.bodies);
    assert!(system_message(&bodies[2]).contains(&format!("Timestamp: {stamp}")));
    assert!(!system_message(&bodies[2]).contains("Active time"));
    assert!(outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Outcome::TurnSummary(summary) => Some(summary.clone()),
            _ => None,
        })
        .all(|summary| summary.session_active_ms > 0));
}

#[test]
fn cadence_continues_across_turns_on_the_session_round_number() {
    let tmp = TempDir::new("status-turns");
    // Turn one: two rounds. Turn two: one round.
    let stub = start_stub(vec![
        tool_reply(
            &[native_call(0, "a", &shell_json("echo a", None, None))],
            "",
            (10, 2),
        ),
        reply_one("first done"),
        reply_one("second done"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    with_active_time(&mut cfg, true, 2);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock),
    );
    assert_eq!(send(&mut session, &cfg, "first"), SendOutcome::Dispatched);
    let first = statuses(&wait_turn_end(&mut session));
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0].round, 2);
    assert_eq!(session.session_round(), 2);

    // The next turn continues the same session-wide cadence: round 3 is not
    // due, and no snapshot is carried from the previous turn.
    assert_eq!(send(&mut session, &cfg, "second"), SendOutcome::Dispatched);
    let second = statuses(&wait_turn_end(&mut session));
    assert!(second.is_empty(), "{second:?}");
    assert_eq!(session.session_round(), 3);
    assert!(session.round_status().is_none());
    let bodies = lock_unpoisoned(&stub.bodies);
    assert!(system_message(&bodies[1]).contains("Active time: "));
    assert!(!system_message(&bodies[2]).contains("gev_harness_status"));
}

#[test]
fn resume_keeps_the_interval_phase_and_the_active_total() {
    let tmp = TempDir::new("status-resume");
    let stub = start_stub(vec![reply_one("first done"), reply_one("second done")]);
    let mut cfg = config(&tmp, &stub.base_url, false);
    with_active_time(&mut cfg, true, 2);
    with_wall_clock(&mut cfg, true, 2);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        None,
    );
    session.enable_state_persistence();
    assert_eq!(send(&mut session, &cfg, "first"), SendOutcome::Dispatched);
    let first = statuses(&wait_turn_end(&mut session));
    assert!(first.is_empty(), "round 1 of 2 is not due: {first:?}");
    session.save_state().unwrap();
    let saved = read_state(&logger.session_dir().join("state.json")).unwrap();
    assert_eq!(saved.session_rounds, 1);
    assert!(saved.active_ms > 0);
    drop(session);

    // A resumed session continues the same session-wide round numbering, so
    // the second round is due exactly where the cadence would have placed it:
    // a fresh session would restart at round 1 and report nothing.
    let mut resumed = Session::resume(logger.session_dir()).unwrap();
    assert_eq!(resumed.session_round(), 1);
    assert_eq!(resumed.active_ms(), saved.active_ms);
    resumed.set_config(cfg.clone());
    resumed
        .attach_exec_scope(scope(&tmp, shell_file(&tmp)))
        .unwrap();
    assert_eq!(send(&mut resumed, &cfg, "second"), SendOutcome::Dispatched);
    let second = statuses(&wait_turn_end(&mut resumed));
    assert_eq!(second.len(), 1, "{second:?}");
    assert_eq!(second[0].round, 2, "the restored phase makes round 2 due");
    // The sampled total carries the resumed active time, not a fresh count.
    assert!(second[0].active_ms.unwrap() >= saved.active_ms);
    assert!(second[0].timestamp.is_some());
    assert!(resumed.active_ms() >= saved.active_ms);
}

#[test]
fn resume_restores_the_round_number_for_a_due_round() {
    let tmp = TempDir::new("status-resume-due");
    let stub = start_stub(vec![
        reply_one("first done"),
        reply_one("second done"),
        reply_one("third done"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, false);
    with_active_time(&mut cfg, true, 2);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        None,
    );
    session.enable_state_persistence();
    for question in ["first", "second"] {
        assert_eq!(send(&mut session, &cfg, question), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
    }
    let before = session.active_time();
    session.save_state().unwrap();
    let saved = read_state(&logger.session_dir().join("state.json")).unwrap();
    assert_eq!(saved.session_rounds, 2);
    drop(session);

    // Round 4 is due (4 % 2 == 0) and its active time includes the resumed
    // total, not a fresh count from zero.
    let mut resumed = Session::resume(logger.session_dir()).unwrap();
    resumed.set_config(cfg.clone());
    resumed
        .attach_exec_scope(scope(&tmp, shell_file(&tmp)))
        .unwrap();
    assert_eq!(resumed.active_ms(), before.as_millis() as u64);
    assert_eq!(send(&mut resumed, &cfg, "third"), SendOutcome::Dispatched);
    let third = statuses(&wait_turn_end(&mut resumed));
    assert!(third.is_empty(), "round 3 is not due: {third:?}");
    assert_eq!(resumed.session_round(), 3);
    assert!(resumed.active_ms() > before.as_millis() as u64);
}

#[test]
fn the_snapshot_is_recorded_in_the_transcript_event_stream() {
    let tmp = TempDir::new("status-transcript");
    let stub = start_stub(vec![reply_one("done")]);
    let mut cfg = config(&tmp, &stub.base_url, false);
    with_active_time(&mut cfg, true, 1);
    with_wall_clock(&mut cfg, true, 1);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        None,
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let sampled = statuses(&outcomes);
    assert_eq!(sampled.len(), 1, "{outcomes:?}");
    let rows = events(&logger);
    let recorded = events_of(&rows, "round_status");
    assert_eq!(recorded.len(), 1, "{rows:?}");
    let row = &recorded[0];
    assert_eq!(row["round"], sampled[0].round);
    assert_eq!(row["active_ms"], sampled[0].active_ms.unwrap());
    assert_eq!(
        row["timestamp"],
        sampled[0].timestamp.clone().unwrap().as_str()
    );
    // The record is the transcript's copy of history: it survives even
    // though the model context carries the snapshot only for its round.
    let bodies = lock_unpoisoned(&stub.bodies);
    let system = system_message(&bodies[0]);
    assert!(system.contains(&format!(
        "Active time: {}",
        gev_ai::session::round_status::compact_duration(sampled[0].active_ms.unwrap())
    )));
}

#[test]
fn round_status_events_carry_the_turn_they_belong_to() {
    let tmp = TempDir::new("status-turn-attr");
    let stub = start_stub(vec![reply_one("first done"), reply_one("second done")]);
    let mut cfg = config(&tmp, &stub.base_url, false);
    with_active_time(&mut cfg, true, 1);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        None,
    );
    for question in ["first", "second"] {
        assert_eq!(send(&mut session, &cfg, question), SendOutcome::Dispatched);
        let _ = wait_turn_end(&mut session);
    }
    let rows = events(&logger);
    let recorded = events_of(&rows, "round_status");
    assert_eq!(recorded.len(), 2, "{rows:?}");
    // The first turn's snapshot belongs to turn 1, not to the turn counter's
    // previous value (0) or the next turn.
    assert_eq!(recorded[0]["turn_id"], 1, "{:?}", recorded[0]);
    assert_eq!(recorded[0]["round"], 1, "{:?}", recorded[0]);
    assert_eq!(recorded[1]["turn_id"], 2, "{:?}", recorded[1]);
    assert_eq!(recorded[1]["round"], 2, "{:?}", recorded[1]);
}

/// A store that answers only the first read: the follow-up round's
/// credential resolution fails mid-turn.
struct OneReadStore {
    reads: AtomicUsize,
    origin: String,
}

impl CredentialStore for OneReadStore {
    fn resolve_credential(&self, _: &str) -> Result<String, StoreError> {
        Err(StoreError::Unavailable)
    }

    fn get_credential(&self, _: &str) -> Result<CredentialEnvelope, CredentialError> {
        let read = self.reads.fetch_add(1, Ordering::SeqCst);
        if read > 0 {
            return Err(CredentialError::Unavailable);
        }
        Ok(CredentialEnvelope::new(self.origin.clone(), "sk-one-read").unwrap())
    }
}

#[test]
fn a_refused_follow_up_batch_consumes_no_round_and_reports_no_status() {
    let tmp = TempDir::new("status-refused-batch");
    let stub = start_stub(vec![
        tool_reply(
            &[native_call(0, "a", &shell_json("echo a", None, None))],
            "",
            (10, 2),
        ),
        reply_one("never dispatched"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, true);
    cfg.auth = AuthMethod::Stored;
    cfg.credential = "stub-main".to_string();
    with_active_time(&mut cfg, true, 1);
    let logger = make_logger(&tmp);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        Some(mock),
    );
    session.attach_store(Arc::new(OneReadStore {
        reads: AtomicUsize::new(0),
        origin: stub.base_url.clone(),
    }));
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    // Round 1 ran and reported its snapshot; the refused follow-up reported
    // nothing, consumed no round and was never dispatched.
    let sampled = statuses(&outcomes);
    assert_eq!(sampled.len(), 1, "{outcomes:?}");
    assert_eq!(sampled[0].round, 1);
    assert_eq!(session.session_round(), 1);
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome,
        Outcome::Notice(text) if text.contains("credential store became unavailable")
    )), "{outcomes:?}");
    let rows = events(&logger);
    let recorded = events_of(&rows, "round_status");
    assert_eq!(recorded.len(), 1, "{rows:?}");
    assert_eq!(recorded[0]["round"], 1);
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 1);
}

#[test]
fn an_interrupted_session_does_not_replay_its_due_round_on_resume() {
    let tmp = TempDir::new("status-interrupt");
    let stub = start_stub(vec![
        reply_one("first done"),
        reply_one("second done"),
        reply_one("third done"),
    ]);
    let mut cfg = config(&tmp, &stub.base_url, false);
    with_active_time(&mut cfg, true, 1);
    let logger = make_logger(&tmp);
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        Some(logger.clone()),
        None,
    );
    session.enable_state_persistence();
    assert_eq!(send(&mut session, &cfg, "first"), SendOutcome::Dispatched);
    let first = statuses(&wait_turn_end(&mut session));
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0].round, 1);

    // Round 2 is due at the start of turn 2; the process dies mid-turn, so
    // the full state (still turn 1's) is never rewritten.
    assert_eq!(send(&mut session, &cfg, "second"), SendOutcome::Dispatched);
    assert_eq!(session.session_round(), 2);
    drop(session);
    let saved = read_state(&logger.session_dir().join("state.json")).unwrap();
    assert_eq!(saved.session_rounds, 1, "the full state stays at turn 1's save");

    // Resume: the durable counter keeps the cadence, so the next round is 3
    // and the interrupted round 2 is not reported again.
    let mut resumed = Session::resume(logger.session_dir()).unwrap();
    assert_eq!(resumed.session_round(), 2);
    resumed.set_config(cfg.clone());
    resumed
        .attach_exec_scope(scope(&tmp, shell_file(&tmp)))
        .unwrap();
    assert_eq!(send(&mut resumed, &cfg, "third"), SendOutcome::Dispatched);
    let third = statuses(&wait_turn_end(&mut resumed));
    assert_eq!(third.len(), 1, "{third:?}");
    assert_eq!(third[0].round, 3, "round 2 is not replayed on resume");
    // The interrupted session's transcript keeps its two snapshots; the
    // resumed session carries no logger of its own until a host attaches one.
    let rows = events(&logger);
    let rounds: Vec<u64> = events_of(&rows, "round_status")
        .iter()
        .map(|row| row["round"].as_u64().unwrap())
        .collect();
    assert_eq!(rounds, vec![1, 2], "{rows:?}");
}

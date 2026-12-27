//! Turn statistics accumulation.
#![allow(dead_code, unused_imports)]

include!("support/se1_shell_harness.rs");

// ---- Turn statistics accumulation (v3 Part 2) ----

fn reply_with_usage(text: &str, usage: serde_json::Value) -> String {
    sse_response(&[
        content_delta(text),
        serde_json::json!({"choices": [], "usage": usage}),
    ])
}

fn tool_reply_with_usage(
    calls: &[serde_json::Value],
    commentary: &str,
    usage: serde_json::Value,
) -> String {
    sse_response(&[
        serde_json::json!({"choices": [{
            "delta": {"content": commentary, "tool_calls": calls},
            "finish_reason": "tool_calls",
        }]}),
        serde_json::json!({"choices": [], "usage": usage}),
    ])
}

#[test]
fn turn_summary_combines_two_rounds_and_tool_counts_without_recording() {
    let tmp = TempDir::new("turn-summary-two-rounds");
    let batch = tool_reply_with_usage(
        &[
            native_call(0, "ok", &shell_json("echo ok", None, None)),
            native_call(1, "bad", "{not-json"),
            native_call(2, "fail", &shell_json("echo fail", None, None)),
        ],
        "",
        serde_json::json!({
            "prompt_tokens": 100,
            "completion_tokens": 20,
            "prompt_tokens_details": {"cached_tokens": 40},
            "completion_tokens_details": {"reasoning_tokens": 5},
            "cost": 0.25
        }),
    );
    let final_reply = reply_with_usage(
        "done",
        serde_json::json!({
            "prompt_tokens": 180,
            "completion_tokens": 10,
            "prompt_tokens_details": {
                "cached_tokens": 60,
                "cache_creation_tokens": 4
            },
            "completion_tokens_details": {"reasoning_tokens": 3}
        }),
    );
    let stub = start_stub(vec![batch, final_reply]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    mock.script_outcome(ExecOutcome::Exited(2));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock.clone()),
    );
    assert_eq!(send(&mut session, &cfg, "go"), SendOutcome::Dispatched);
    let outcomes = wait_turn_end(&mut session);
    let summaries = turn_summaries(&outcomes);
    assert_eq!(summaries.len(), 1, "{outcomes:?}");
    let summary = &summaries[0];
    assert_eq!(summary.usage.input, Some(280));
    assert_eq!(summary.usage.output, Some(30));
    assert_eq!(summary.usage.cache_read, Some(100));
    assert_eq!(summary.usage.cache_write, Some(4));
    assert_eq!(summary.usage.reasoning, Some(8));
    assert_eq!(summary.usage.cost, Some(0.25));
    assert_eq!(summary.requests, 2);
    assert_eq!(summary.tool_calls, 3);
    assert_eq!(summary.tool_failures, 2);
    assert_eq!(summary.peak_prompt_tokens, 180);
    assert_eq!(summary.trim_count, 0);
    assert_eq!(summary.trim_bytes, 0);
    let summary_at = outcomes
        .iter()
        .position(|outcome| matches!(outcome, Outcome::TurnSummary(_)))
        .unwrap();
    let ended_at = outcomes
        .iter()
        .position(|outcome| matches!(outcome, Outcome::TurnEnded))
        .unwrap();
    assert!(summary_at < ended_at, "summary precedes TurnEnded: {outcomes:?}");
    assert_eq!(mock.calls(), 2);
    assert_eq!(lock_unpoisoned(&stub.bodies).len(), 2);
}

#[test]
fn turn_summary_second_turn_starts_from_zero() {
    let tmp = TempDir::new("turn-summary-reset");
    let batch = tool_reply_with_usage(
        &[
            native_call(0, "ok", &shell_json("echo ok", None, None)),
            native_call(1, "bad", "{oops"),
        ],
        "",
        serde_json::json!({
            "prompt_tokens": 50,
            "completion_tokens": 10,
            "prompt_tokens_details": {"cached_tokens": 20},
            "completion_tokens_details": {"reasoning_tokens": 4},
            "cost": 1.5
        }),
    );
    let stub = start_stub(vec![
        batch,
        reply_with_usage(
            "done",
            serde_json::json!({"prompt_tokens": 70, "completion_tokens": 5}),
        ),
        reply_with_usage(
            "second done",
            serde_json::json!({"prompt_tokens": 7, "completion_tokens": 2}),
        ),
    ]);
    let cfg = config(&tmp, &stub.base_url, true);
    let mock = Arc::new(MockExecutor::new());
    mock.script_outcome(ExecOutcome::Exited(0));
    let mut session = shell_session(
        &cfg,
        scope(&tmp, shell_file(&tmp)),
        None,
        Some(mock),
    );
    assert_eq!(send(&mut session, &cfg, "first"), SendOutcome::Dispatched);
    let first = wait_turn_end(&mut session);
    let first_summaries = turn_summaries(&first);
    assert_eq!(first_summaries.len(), 1, "{first:?}");
    assert_eq!(first_summaries[0].requests, 2);
    assert_eq!(first_summaries[0].tool_calls, 2);
    assert_eq!(first_summaries[0].tool_failures, 1);
    assert_eq!(first_summaries[0].usage.cache_read, Some(20));
    assert_eq!(first_summaries[0].usage.reasoning, Some(4));
    assert_eq!(first_summaries[0].usage.cost, Some(1.5));
    assert_eq!(first_summaries[0].peak_prompt_tokens, 70);

    assert_eq!(send(&mut session, &cfg, "second"), SendOutcome::Dispatched);
    let second = wait_turn_end(&mut session);
    let second_summaries = turn_summaries(&second);
    assert_eq!(second_summaries.len(), 1, "{second:?}");
    let summary = &second_summaries[0];
    assert_eq!(summary.requests, 1);
    assert_eq!(summary.tool_calls, 0);
    assert_eq!(summary.tool_failures, 0);
    assert_eq!(summary.peak_prompt_tokens, 7);
    assert_eq!(summary.trim_count, 0);
    assert_eq!(summary.trim_bytes, 0);
    assert_eq!(summary.usage.input, Some(7));
    assert_eq!(summary.usage.output, Some(2));
    assert_eq!(summary.usage.cache_read, None);
    assert_eq!(summary.usage.cache_write, None);
    assert_eq!(summary.usage.reasoning, None);
    assert_eq!(summary.usage.cost, None);
}

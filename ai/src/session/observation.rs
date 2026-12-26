//! Poll-boundary observations, independent of recording and IPC.
use super::*;
use crate::ailog::redact_with;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestOrigin {
    pub session_id: String,
    pub turn: u64,
    pub request: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestEndKind {
    Done,
    Error,
    Disconnected,
    Cancelled,
    Reset,
}

#[derive(Clone, Debug)]
pub struct RequestSnapshot {
    pub origin: RequestOrigin,
    pub end: Option<RequestEndKind>,
    pub host_elapsed: Duration,
    pub provider_duration_ms: Option<u64>,
    pub ttft_ms: Option<u64>,
    pub status: Option<u16>,
    pub usage: Option<Usage>,
}

#[derive(Clone, Debug)]
pub struct DisplayField {
    pub text: String,
    pub truncated: bool,
    pub withheld: bool,
}

impl DisplayField {
    fn withheld() -> Self {
        Self {
            text: String::new(),
            truncated: false,
            withheld: true,
        }
    }

    fn new(input: Option<&str>, limit: usize) -> Self {
        let Some(input) = input else {
            return Self::withheld();
        };
        let mut text = String::new();
        let mut cut = 0;
        const MARKER: &str = "…";
        for c in input.chars() {
            if c.is_control()
                || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
            {
                text.extend(c.escape_unicode());
            } else {
                text.push(c);
            }
            if text.len() + MARKER.len() <= limit {
                cut = text.len();
            } else if text.len() > limit {
                text.truncate(cut);
                text.push_str(MARKER);
                return Self {
                    text,
                    truncated: true,
                    withheld: false,
                };
            }
        }
        Self {
            text,
            truncated: false,
            withheld: false,
        }
    }
}

/// Describes a committed worker. Native acquisition may still fail.
#[derive(Clone, Debug)]
pub struct DispatchDescription {
    pub origin: RequestOrigin,
    pub execution_id: ExecutionId,
    pub dispatch_id: DispatchId,
    pub dialect: ExecDialect,
    pub command: DisplayField,
    pub cwd: DisplayField,
}

/// Monotonic timestamps from the host's poll thread. Consumption precedes
/// result processing and any synchronous provider redispatch in that poll.
#[derive(Clone, Copy, Debug)]
pub enum ExecutionTransition {
    Installed(Instant),
    Consumed(Instant),
}

impl DispatchDescription {
    pub(super) fn new(origin: RequestOrigin, req: &PreparedExecRequest) -> Self {
        Self {
            origin,
            execution_id: req.execution_id,
            dispatch_id: req.dispatch_id,
            dialect: req.shell.dialect,
            command: DisplayField::new(Some(&req.command), 1024),
            cwd: DisplayField::new(req.cwd.to_str(), 512),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldStage {
    Live,
    ResultPending,
    Transferring,
    Held,
    Unconfirmed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionHold {
    pub origin: RequestOrigin,
    pub execution_id: ExecutionId,
    pub dispatch_id: DispatchId,
    pub stage: HoldStage,
    pub token: Option<CustodyId>,
}

impl Session {
    /// The execution timing boundary crossed by the most recent poll.
    pub fn execution_transition(&self) -> Option<ExecutionTransition> {
        self.execution_transition
    }

    /// Project host diagnostics against the currently registered secrets
    /// using the same display escaping as live dispatch descriptions.
    /// Diagnostics keep the provider-key scrub that the live dispatch
    /// preview no longer applies: this surface renders error and
    /// authentication detail, not execution inputs.
    pub fn diagnostic_field(&self, input: &str, limit: usize) -> DisplayField {
        let (clean, _) = redact_with(&self.secrets.snapshot(), input);
        DisplayField::new(Some(&clean), limit)
    }

    pub fn execution_hold(&mut self) -> Option<ExecutionHold> {
        self.refresh_custody_hold();
        if let Some(worker) = self.exec_live.first() {
            let origin = worker.description.origin.clone();
            let execution_id = worker.handle.execution_id;
            let dispatch_id = worker.handle.dispatch_id;
            let stage = if worker.handle.worker.is_finished() {
                HoldStage::ResultPending
            } else {
                HoldStage::Live
            };
            return Some(ExecutionHold {
                origin,
                execution_id,
                dispatch_id,
                stage,
                token: None,
            });
        }
        if let Some(item) = self.transferred.first() {
            let (stage, token) = match item.watch.status() {
                (false, _) => (HoldStage::Transferring, None),
                (true, Some(id)) => (HoldStage::Held, Some(id)),
                (true, None) => (HoldStage::Unconfirmed, None),
            };
            return Some(ExecutionHold {
                origin: item.origin.clone(),
                execution_id: item.execution_id,
                dispatch_id: item.dispatch_id,
                stage,
                token,
            });
        }
        if let Some(item) = self.held_custody.first() {
            return Some(ExecutionHold {
                origin: item.origin.clone(),
                execution_id: item.execution_id,
                dispatch_id: item.dispatch_id,
                stage: HoldStage::Held,
                token: Some(item.custody_id),
            });
        }
        if let Some(item) = self.exec_unconfirmed.first() {
            return Some(ExecutionHold {
                origin: item.origin.clone(),
                execution_id: item.execution_id,
                dispatch_id: item.dispatch_id,
                stage: HoldStage::Unconfirmed,
                token: None,
            });
        }
        let (origin, execution_id, dispatch_id) = self.last_hold.as_ref()?;
        if exec::custody_failure(*dispatch_id).is_some() {
            return Some(ExecutionHold {
                origin: origin.clone(),
                execution_id: *execution_id,
                dispatch_id: *dispatch_id,
                stage: HoldStage::Unconfirmed,
                token: None,
            });
        }
        None
    }

    pub fn retirement_summary(&self) -> Option<exec::RetirementSummary> {
        self.transferred
            .iter()
            .find_map(|item| item.watch.summary())
            .or_else(|| self.terminals.last().cloned())
    }

    pub fn retirement_summary_for(
        &self,
        execution_id: ExecutionId,
    ) -> Option<exec::RetirementSummary> {
        self.transferred
            .iter()
            .filter_map(|item| item.watch.summary())
            .find(|summary| summary.execution_id == execution_id)
            .or_else(|| {
                self.terminals
                    .iter()
                    .rev()
                    .find(|summary| summary.execution_id == execution_id)
                    .cloned()
            })
    }

    /// Also covers last-holder failures from a different Session attached to
    /// this same executor. A clean registry snapshot is not enough for reuse.
    pub fn executor_retirement_pending(&self) -> bool {
        self.executor.as_ref().is_some_and(exec::executor_failed)
    }

    /// Every live or transferred execution's bounded description, in
    /// admission order, for the host's live dispatch preview.
    pub fn live_dispatches(&self) -> Vec<DispatchDescription> {
        self.exec_live
            .iter()
            .map(|worker| worker.description.clone())
            .chain(self.transferred.iter().map(|item| item.description.clone()))
            .collect()
    }

    pub fn live_dispatch(&self) -> Option<DispatchDescription> {
        self.live_dispatches().into_iter().next()
    }

    pub fn request_ordinal(&self) -> u64 {
        self.turn_request_seq
    }

    pub(super) fn worktree_dir(&self) -> PathBuf {
        self.exec_scope
            .as_ref()
            .map(|scope| scope.base_cwd.clone())
            .unwrap_or_else(|| self.start_cwd.clone())
    }

    pub(super) fn request_origin(&self) -> RequestOrigin {
        RequestOrigin {
            session_id: self.id.clone(),
            turn: self.turn_seq,
            request: self.turn_request_seq,
        }
    }

    pub fn current_request(&self) -> Option<RequestSnapshot> {
        let facts = self.request_facts.as_ref()?;
        let (timing, usage) = facts.observation();
        Some(RequestSnapshot {
            origin: self.request_origin(),
            end: None,
            host_elapsed: self.log_req_started?.elapsed(),
            provider_duration_ms: timing.map(|t| t.0),
            ttft_ms: timing.and_then(|t| t.1),
            status: facts.status(),
            usage,
        })
    }

    pub fn last_request(&self) -> Option<&RequestSnapshot> {
        self.last_request.as_ref()
    }

    pub(super) fn end_request(&mut self, end: RequestEndKind, usage: Option<Usage>) {
        if let Some(mut snapshot) = self.current_request() {
            snapshot.end = Some(end);
            snapshot.usage = usage.or(snapshot.usage);
            self.last_request = Some(snapshot);
        }
        self.request_facts = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn fields_keep_input_verbatim_before_clipping_and_keep_escape_sequences_whole() {
        // The live dispatch preview shows execution inputs as they
        // are: a credential-shaped string survives verbatim, exactly
        // as the recording holds it.
        let field = DisplayField::new(Some("run secret-canary now"), 1024);
        assert_eq!(field.text, "run secret-canary now");
        assert!(!field.truncated && !field.withheld);
        let input = format!("{}secret-canary", "界".repeat(340));
        let field = DisplayField::new(Some(&input), 1024);
        assert!(field.truncated && field.text.len() <= 1024);
        assert!(field.text.starts_with(&"界".repeat(300)));
        assert!(!field.text.contains("[redacted]"));
        let input = format!("{}\n\u{202e}next", "界".repeat(169));
        let field = DisplayField::new(Some(&input), 512);
        assert_eq!(field.text, format!("{}…", "界".repeat(169)));
        assert!(field.truncated);
        let field = DisplayField::new(Some("a\n\u{202e}\x1b"), 1024);
        assert_eq!(field.text, r"a\u{a}\u{202e}\u{1b}");
        assert!(DisplayField::new(None, 512).withheld);
    }

    #[test]
    fn partial_facts_freeze_once_and_late_writes_stay_retired() {
        for kind in [
            RequestEndKind::Error,
            RequestEndKind::Disconnected,
            RequestEndKind::Cancelled,
            RequestEndKind::Reset,
        ] {
            let mut session = Session::new();
            let facts = RequestFacts::new();
            facts.record_usage(serde_json::json!({"cost":0.5, "prompt_tokens":9}));
            session.request_facts = Some(facts.clone());
            session.log_req_started = Some(Instant::now() - Duration::from_secs(2));
            let (tx, rx) = mpsc::channel();
            session.rx = Some(rx);
            match kind {
                RequestEndKind::Error => {
                    facts.record_timing(43, Some(11));
                    tx.send(AiEvent::Error("failure".into())).unwrap();
                    session.poll();
                }
                RequestEndKind::Disconnected => {
                    drop(tx);
                    assert!(matches!(
                        session.poll().as_slice(),
                        [Outcome::Disconnected, Outcome::TurnEnded]
                    ));
                }
                RequestEndKind::Cancelled => {
                    session.cancel();
                }
                RequestEndKind::Reset => session.reset(),
                RequestEndKind::Done => unreachable!(),
            }
            facts.record_timing(999, None);
            facts.record_usage(serde_json::json!({"prompt_tokens":100}));
            let last = session.last_request().unwrap();
            assert_eq!(last.end, Some(kind));
            assert_eq!(
                last.provider_duration_ms,
                (kind == RequestEndKind::Error).then_some(43)
            );
            assert_eq!(last.ttft_ms, (kind == RequestEndKind::Error).then_some(11));
            assert!(last.host_elapsed >= Duration::from_secs(2));
            let usage = last.usage.as_ref().unwrap();
            assert_eq!(usage.prompt_tokens, Some(9));
            assert_eq!(usage.completion_tokens, None);
            assert_eq!(usage.cost, Some(0.5));
            assert!(session.current_request().is_none());
            session.request_facts = Some(RequestFacts::new());
            let next = session.current_request().unwrap();
            assert!(next.usage.is_none() && next.provider_duration_ms.is_none());
        }
    }

}

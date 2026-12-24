//! Keep full structured evidence. Only the rendering is lossy.
use crate::diagnostics::MAX_BYTES;
use gev_ai::ailog::{
    AiLogger, ExecutionShutdown, ShutdownDecision, ShutdownPending, ShutdownRow, ShutdownSummary,
};
use gev_ai::exec::{
    CustodyId, CustodyPhase, CustodyReport, DispatchId, ExecutionId, ExecutorFailure,
    ResourceState, ResourceStatus, ShutdownOutcome,
};
use gev_ai::session::{ExecutionHold, HoldStage};
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Debug)]
pub(super) struct Snapshot {
    pub hold: Option<ExecutionHold>,
    pub reports: Vec<CustodyReport>,
    pub failures: Vec<ExecutorFailure>,
    pub pending: Result<usize, String>,
    pub resources: Vec<ResourceStatus>,
}

impl Snapshot {
    pub fn progressing(&self) -> bool {
        matches!(self.pending, Ok(n) if n > 0)
            || self.failures.iter().any(|f| f.in_flight)
            || self.hold.as_ref().is_some_and(|h| {
                matches!(
                    h.stage,
                    HoldStage::Transferring | HoldStage::ResultPending | HoldStage::Live
                )
            })
    }
}

#[derive(Default, Debug)]
pub(super) struct Health {
    pub shutdown: Option<ShutdownOutcome>,
    pub pending: Option<Result<usize, String>>,
    pub uncertain: bool,
    // None: reportless. Some(0): synthetic unconfirmed. Never conflate
    // either with a real token, even for the same dispatch.
    pub rows: BTreeMap<(Option<CustodyId>, DispatchId), Row>,
}

#[derive(Debug, Default)]
pub(super) struct Row {
    pub returned: bool,
    pub session: bool,
    pub returned_execution: Option<ExecutionId>,
    pub session_execution: Option<ExecutionId>,
    pub report: Option<CustodyReport>,
    pub resource: Option<ResourceStatus>,
    pub hold: Option<ExecutionHold>,
    pub failure: Option<ExecutorFailure>,
}

impl Health {
    pub fn clean(&self) -> bool {
        matches!(self.shutdown, Some(ShutdownOutcome::Drained))
            && matches!(self.pending, Some(Ok(0)))
            && !self.uncertain
            && self.rows.is_empty()
    }

    fn merge(&mut self, mut r: CustodyReport) -> &mut Row {
        let row = self
            .rows
            .entry((Some(r.custody_id), r.dispatch_id))
            .or_default();
        if let Some(old) = &row.report {
            self.uncertain |= old.execution_id != r.execution_id;
            if r.last_error.is_none() {
                r.last_error.clone_from(&old.last_error);
            }
        }
        row.report = Some(r);
        row
    }

    pub fn record(&mut self, outcome: ShutdownOutcome) {
        if let ShutdownOutcome::Outstanding(reports) = &outcome {
            for r in reports {
                let row = self.merge(r.clone());
                row.returned = true;
                row.returned_execution = Some(r.execution_id);
            }
        }
        self.shutdown = Some(outcome);
    }

    pub fn reconcile(&mut self, snapshot: Snapshot) {
        self.pending = Some(snapshot.pending);
        for r in snapshot.reports {
            let execution = r.execution_id;
            let row = self.merge(r);
            row.session = true;
            row.session_execution = Some(execution);
        }
        for r in snapshot.resources {
            let key = (Some(r.report.custody_id), r.report.dispatch_id);
            // Retain later evidence for earlier failures, even after recovery.
            let inconsistent = !r.charged
                && (r.acquisition_unknown
                    || r.owner != ResourceState::Disposed
                    || r.report.phase != CustodyPhase::Reclaimed
                    || !r.report.leader_exit_known
                    || r.report.live_members != Some(0)
                    || r.report.resources_not_reclaimed
                    || r.report.custody_id.0 == 0);
            self.uncertain |= inconsistent;
            if r.charged || inconsistent || self.rows.contains_key(&key) {
                let row = self.merge(r.report.clone());
                row.resource = Some(r);
            }
        }
        if let Some(h) = snapshot.hold {
            let synthetic = self.rows.contains_key(&(Some(CustodyId(0)), h.dispatch_id));
            let token = h.token.or_else(|| synthetic.then_some(CustodyId(0)));
            let row = self.rows.entry((token, h.dispatch_id)).or_default();
            row.hold = Some(h);
        }
        for root in snapshot.failures {
            let id = root.failure.dispatch_id;
            let key = self
                .rows
                .iter()
                .find(|(k, row)| k.1 == id && row.hold.is_some())
                .map(|(k, _)| *k)
                .unwrap_or((None, id));
            self.rows.entry(key).or_default().failure = Some(root);
        }
    }

    pub fn record_shutdown(&self, log: &AiLogger, original_status: i32) {
        if self.clean() {
            return;
        }
        log.begin_execution_shutdown();
        let mut rows_admitted = 0;
        for (index, (&(token, dispatch), row)) in self.rows.iter().enumerate() {
            rows_admitted += usize::from(log.execution_shutdown(ExecutionShutdown::Row(
                row.project(log, index + 1, token, dispatch),
            )));
        }
        log.execution_shutdown(ExecutionShutdown::Summary(ShutdownSummary {
            original_status,
            decision: match self.shutdown {
                Some(ShutdownOutcome::Drained) => ShutdownDecision::Drained,
                Some(ShutdownOutcome::Outstanding(_)) => ShutdownDecision::Outstanding,
                None => ShutdownDecision::Unknown,
            },
            pending: match self.pending {
                Some(Ok(n)) => ShutdownPending::Count(n),
                Some(Err(_)) => ShutdownPending::AccountingFault,
                None => ShutdownPending::Unknown,
            },
            uncertain: self.uncertain,
            rows_total: self.rows.len(),
            rows_admitted,
        }));
    }

    pub fn warning(&self) -> Option<String> {
        if self.clean() {
            return None;
        }
        let pending = match self.pending {
            Some(Ok(n)) => n.to_string(),
            Some(Err(_)) => "accounting-fault".into(),
            None => "unknown".into(),
        };
        let decision = match self.shutdown {
            Some(ShutdownOutcome::Drained) => "drained",
            Some(ShutdownOutcome::Outstanding(_)) => "outstanding",
            None => "unknown",
        };
        let faults = usize::from(matches!(self.pending, Some(Err(_))));
        let mut msg = format!("gev: unresolved shell custody total={} shutdown={decision} pending={pending} accounting_faults={faults} uncertain={}\n", self.rows.len(), self.uncertain);
        let mut shown = 0;
        // Reserve room for both the label and the largest possible usize.
        for (&(id, dispatch), row) in self.rows.iter().take(8) {
            let line = row.render(id, dispatch);
            if msg.len() + line.len() + 40 > MAX_BYTES {
                break;
            }
            msg.push_str(&line);
            shown += 1;
        }
        writeln!(msg, "omitted={}", self.rows.len() - shown).unwrap();
        Some(msg)
    }
}

// Backend error strings can contain arbitrary panic payloads, paths, and
// environment values. Project only known diagnostics. Preserve the originals
// in structured custody evidence, never pass them to a stream formatter.
fn safe_error(error: &str) -> &'static str {
    match error {
        "custody settlement interrupted by unwind; lease retained" => {
            "settlement interrupted; lease retained"
        }
        "process acquisition outcome unknown during unwind" => "acquisition unknown",
        _ if error.starts_with("custody could not be confirmed:") => "custody unconfirmed",
        _ if error.starts_with("custody entry missing when late deposit arrived") => {
            "late deposit after rollback or eviction"
        }
        _ if error.starts_with("resource obligation:") => "resource obligation",
        _ if error.contains("panicked") => "cleanup panic",
        _ => "[detail withheld]",
    }
}

fn field(value: &str, limit: usize) -> String {
    let mut s = String::new();
    for c in value.chars() {
        let before = s.len();
        if c.is_control()
            || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        {
            s.extend(c.escape_unicode());
        } else {
            s.push(c);
        }
        if s.len() + '…'.len_utf8() > limit {
            s.truncate(before);
            s.push('…');
            break;
        }
    }
    s
}

impl Row {
    fn project(
        &self,
        log: &AiLogger,
        ordinal: usize,
        token: Option<CustodyId>,
        dispatch: DispatchId,
    ) -> ShutdownRow<'_> {
        let report = self.report.as_ref();
        let resource = self.resource.as_ref();
        let hold = self.hold.as_ref();
        let worker = self.failure.as_ref();
        let terminal = worker.and_then(|f| f.terminal.as_ref());
        let ids = [
            report.map(|r| r.execution_id),
            hold.map(|h| h.execution_id),
            worker.map(|w| w.failure.execution_id),
            self.returned_execution,
            self.session_execution,
            resource.map(|r| r.report.execution_id),
            terminal.map(|t| t.execution_id),
        ];
        // Only join a single consistent execution on the process-wide
        // dispatch identity. The hold and the log have independent Session
        // envelopes, including after replacement.
        let execution_id = ids.into_iter().flatten().next();
        let origin = execution_id
            .filter(|id| ids.into_iter().flatten().all(|other| other == *id))
            .filter(|_| terminal.is_none_or(|t| t.dispatch_id == dispatch))
            .and_then(|id| {
                if let Some(hold) = hold.filter(|h| {
                    h.dispatch_id == dispatch && h.origin.session_id == log.session_id()
                }) {
                    Some((hold.origin.turn, hold.origin.request))
                } else {
                    log.execution_origin(id.0, dispatch.0)
                }
            });
        let (owner, operation, panicked) = match resource.map(|r| &r.owner) {
            Some(ResourceState::Retained {
                operation,
                panicked,
                ..
            }) => {
                let op = match *operation {
                    "release_reclaimed"
                    | "release_ownership_lost"
                    | "dispose_abandoned"
                    | "late_deposit_unclaimed"
                    | "duplicate_deposit" => *operation,
                    _ => "[detail withheld]",
                };
                (Some("retained"), Some(op), Some(*panicked))
            }
            state => (
                state.map(|state| match state {
                    ResourceState::Active => "active",
                    ResourceState::Reclaimer => "reclaimer",
                    ResourceState::Quarantined => "quarantined",
                    ResourceState::Disposing => "disposing",
                    ResourceState::AwaitingDeposit => "awaiting_deposit",
                    ResourceState::Depositing => "depositing",
                    ResourceState::Disposed => "disposed",
                    ResourceState::UnknownAcquisition => "unknown_acquisition",
                    ResourceState::Retained { .. } => unreachable!(),
                }),
                None,
                None,
            ),
        };
        ShutdownRow {
            ordinal,
            dispatch_id: dispatch.0,
            execution_id: execution_id.map(|id| id.0),
            custody_id: token.map(|id| id.0),
            origin,
            returned: self.returned,
            session: self.session,
            returned_execution_id: self.returned_execution.map(|id| id.0),
            session_execution_id: self.session_execution.map(|id| id.0),
            resource_execution_id: resource.map(|r| r.report.execution_id.0),
            hold_execution_id: hold.map(|h| h.execution_id.0),
            worker_execution_id: worker.map(|w| w.failure.execution_id.0),
            hold_stage: hold.map(|h| match h.stage {
                HoldStage::Live => "live",
                HoldStage::ResultPending => "result_pending",
                HoldStage::Transferring => "transferring",
                HoldStage::Held => "held",
                HoldStage::Unconfirmed => "unconfirmed",
            }),
            worker_stage: worker.map(|w| match w.failure.stage {
                "unobserved terminal"
                | "in flight"
                | "before offer"
                | "before claim"
                | "joining"
                | "waiter launch"
                | "result processing"
                | "missing registry token"
                | "unconfirmed session drop" => w.failure.stage,
                _ => "[detail withheld]",
            }),
            worker_reason: worker.map(|w| match w.failure.reason {
                "cleanup has no confirmed owner"
                | "worker retirement unconfirmed"
                | "last observer retired" => w.failure.reason,
                _ => "[detail withheld]",
            }),
            in_flight: worker.map(|w| w.in_flight),
            terminal,
            phase: report.map(|r| r.phase.as_str()),
            attempts: report.map(|r| r.attempts),
            age_ms: report.map(|r| u64::try_from(r.age.as_millis()).unwrap_or(u64::MAX)),
            leader_exit_known: report.map(|r| r.leader_exit_known),
            live_members: report.and_then(|r| r.live_members),
            unreclaimed: report.map(|r| r.resources_not_reclaimed),
            owner,
            operation,
            panicked,
            charged: resource.map(|r| r.charged),
            evicted: resource.map(|r| r.report_evicted),
            acquisition_unknown: resource.map(|r| r.acquisition_unknown),
            last_error: report.and_then(|r| r.last_error.as_deref().map(safe_error)),
        }
    }

    fn render(&self, id: Option<CustodyId>, dispatch: DispatchId) -> String {
        let token = match id {
            None => "unknown".into(),
            Some(CustodyId(0)) => "unconfirmed(0)".into(),
            Some(CustodyId(n)) => n.to_string(),
        };
        let exec = self
            .report
            .as_ref()
            .map(|r| r.execution_id)
            .or_else(|| self.hold.as_ref().map(|h| h.execution_id))
            .or_else(|| self.failure.as_ref().map(|f| f.failure.execution_id));
        let mut s = format!(
            "custody={token} dispatch={} execution={}",
            dispatch.0,
            exec.map(|ExecutionId(n)| n.to_string())
                .unwrap_or_else(|| "?".into())
        );
        if self.returned {
            s.push_str(" shutdown");
        }
        if self.session {
            s.push_str(" session");
        }
        if let Some(h) = &self.hold {
            write!(
                s,
                " hold={:?} turn={} request={}",
                h.stage, h.origin.turn, h.origin.request
            )
            .unwrap();
        }
        if let Some(f) = &self.failure {
            write!(
                s,
                " worker={} reason={}",
                field(f.failure.stage, 48),
                field(f.failure.reason, 64)
            )
            .unwrap();
        }
        if let Some(r) = &self.resource {
            let owner = match &r.owner {
                ResourceState::Retained {
                    operation,
                    panicked,
                    ..
                } => format!("retained/{} panic={panicked}", field(operation, 48)),
                state => format!("{state:?}"),
            };
            write!(
                s,
                " owner={owner} charged={} evicted={} unknown={}",
                r.charged, r.report_evicted, r.acquisition_unknown
            )
            .unwrap();
        }
        if let Some(r) = &self.report {
            let members = r
                .live_members
                .map(|n| n.to_string())
                .unwrap_or_else(|| "?".into());
            let error = r.last_error.as_deref().map(safe_error).unwrap_or("none");
            write!(s," phase={} attempts={} age_ms={} leader_exit_known={} members={members} unreclaimed={} error={}",r.phase.as_str(), r.attempts,r.age.as_millis(),r.leader_exit_known,r.resources_not_reclaimed,field(error,128)).unwrap();
        } else {
            s.push_str(" reportless");
        }
        s.push('\n');
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(id: u64) -> CustodyReport {
        CustodyReport {
            custody_id: CustodyId(id),
            execution_id: ExecutionId(1),
            dispatch_id: DispatchId(2),
            phase: CustodyPhase::Failed,
            leader_exit_known: false,
            live_members: None,
            attempts: 4,
            age: std::time::Duration::from_millis(3100),
            last_error: Some("panicked: /private/path SECRET\n\u{202e}\x1b[31m".into()),
            resources_not_reclaimed: false,
        }
    }

    #[test]
    fn sticky_decision_and_latest_resource_facts_keep_prior_error() {
        let mut health = Health::default();
        let first = report(4);
        health.record(ShutdownOutcome::Outstanding(vec![first.clone()]));
        let mut last = first.clone();
        last.phase = CustodyPhase::Reclaimed;
        last.leader_exit_known = true;
        last.live_members = Some(0);
        last.last_error = None;
        health.reconcile(Snapshot {
            hold: None,
            reports: vec![first],
            failures: vec![],
            pending: Ok(0),
            resources: vec![ResourceStatus {
                report: last,
                owner: ResourceState::Disposed,
                charged: false,
                acquisition_unknown: false,
                report_evicted: false,
            }],
        });
        assert!(!health.clean());
        assert_eq!(health.rows.len(), 1);
        let row = health.rows.values().next().unwrap();
        assert!(row.returned && row.session);
        let msg = health.warning().unwrap();
        assert!(msg.contains("phase=reclaimed") && msg.contains("charged=false"));
        assert!(msg.contains("error=cleanup panic") && !msg.contains("SECRET"));
    }

    #[test]
    fn bounded_redacted_rows_keep_synthetic_and_distinct_diagnostic_ids() {
        let mut health = Health::default();
        let mut rows: Vec<_> = (0..24).map(report).collect();
        rows.push(report(3));
        let mut other = report(0);
        other.dispatch_id = DispatchId(4);
        rows.push(other);
        health.record(ShutdownOutcome::Outstanding(rows));
        let text = health.warning().unwrap();
        assert_eq!(health.rows.len(), 25);
        assert_eq!(text.matches("custody=").count(), 8);
        assert_eq!(text.matches("custody=unconfirmed(0)").count(), 2);
        assert!(text.contains("total=25") && text.ends_with("omitted=17\n"));
        assert!(text.len() <= MAX_BYTES && text.lines().count() == 10);
        assert!(
            !text.contains("SECRET") && !text.contains("/private") && !text.contains('\u{202e}')
        );
        assert_eq!(field("\x1b\u{202e}界", 18), r"\u{1b}\u{202e}…");
        assert_eq!(field("界界界界", 10), "界界…");
    }

    #[test]
    fn structured_shutdown_matches_health_order_and_counts_omissions() {
        use gev_ai::ailog::BlockedRecording;
        for count in [12, 96] {
            let recording = BlockedRecording::new();
            let mut health = Health::default();
            health.record(ShutdownOutcome::Outstanding(
                (0..count).map(report).collect(),
            ));
            let mut recovered = report(1);
            recovered.phase = CustodyPhase::Reclaimed;
            recovered.last_error = None;
            recovered.live_members = Some(0);
            recovered.leader_exit_known = true;
            health.reconcile(Snapshot {
                hold: Some(ExecutionHold {
                    origin: gev_ai::session::RequestOrigin {
                        session_id: recording.log.session_id().into(),
                        turn: 7,
                        request: 2,
                    },
                    execution_id: ExecutionId(1),
                    dispatch_id: DispatchId(2),
                    stage: HoldStage::Unconfirmed,
                    token: None,
                }),
                reports: vec![report(1)],
                failures: vec![],
                pending: Ok(0),
                resources: vec![ResourceStatus {
                    report: recovered,
                    owner: ResourceState::Disposed,
                    charged: false,
                    acquisition_unknown: false,
                    report_evicted: false,
                }],
            });
            let foreign = health.rows[&(Some(CustodyId(0)), DispatchId(2))]
                .hold
                .as_ref()
                .unwrap()
                .clone();
            health.rows.insert(
                (None, DispatchId(2)),
                Row {
                    hold: Some(ExecutionHold {
                        origin: gev_ai::session::RequestOrigin {
                            session_id: "foreign".into(),
                            ..foreign.origin
                        },
                        ..foreign
                    }),
                    ..Row::default()
                },
            );
            let expected: Vec<_> = health.rows.keys().copied().collect();
            let id = recording.log.session_id().to_owned();
            health.record_shutdown(&recording.log, 0);
            recording.log.metadata_update(Some("after cutoff"));
            let rows = recording.release();
            assert_eq!(rows.last().unwrap()["kind"], "session_end");
            let summary = &rows[rows.len() - 2];
            assert_eq!(summary["scope"], "summary");
            let recorded = &rows[1..rows.len() - 2];
            assert!(recorded.len() > 8);
            assert_eq!(summary["rows_total"], expected.len());
            assert_eq!(summary["rows_admitted"], recorded.len());
            assert_eq!(summary["rows_omitted"], expected.len() - recorded.len());
            assert_eq!(summary["decision"], "outstanding");
            assert_eq!(summary["original_status"], 0);
            assert_eq!(summary["exit_status"], 3);
            for (index, (row, (token, dispatch))) in recorded.iter().zip(expected).enumerate() {
                assert_eq!(row["ordinal"], index + 1);
                assert_eq!(row["scope"], "row");
                assert_eq!(row["session_id"], id);
                assert_eq!(row["dispatch_id"], dispatch.0);
                assert_eq!(row["custody_id"], serde_json::json!(token.map(|id| id.0)));
                assert!(!row.to_string().contains("/private"));
            }
            assert_eq!(recorded[0]["token_kind"], "reportless");
            assert!(recorded[0]["origin_turn"].is_null());
            assert_eq!(recorded[1]["token_kind"], "synthetic");
            assert_eq!(recorded[1]["origin_turn"], 7);
            assert_eq!(recorded[1]["origin_request"], 2);
            assert_eq!(recorded[2]["token_kind"], "real");
            assert_eq!(recorded[2]["phase"], "reclaimed");
            assert_eq!(recorded[2]["charged"], false);
            assert_eq!(recorded[2]["returned"], true);
            assert_eq!(recorded[2]["last_error"], "cleanup panic");
            if count == 96 {
                assert!(summary["rows_omitted"].as_u64().unwrap() > 0);
                assert_eq!(summary["recording_incomplete"], true);
                assert_eq!(summary["shutdown_losses"], summary["rows_omitted"]);
            } else {
                assert_eq!(summary["rows_omitted"], 0);
            }
        }
    }

    #[test]
    fn pending_fault_and_uncertain_decisions_need_no_invented_row() {
        for (pending, decision, state, count) in [
            (
                Some(Ok(1)),
                Some(ShutdownOutcome::Drained),
                "count",
                Some(1),
            ),
            (
                Some(Err("private detail".into())),
                Some(ShutdownOutcome::Drained),
                "accounting_fault",
                None,
            ),
            (None, None, "unknown", None),
        ] {
            let recording = gev_ai::ailog::BlockedRecording::new();
            let health = Health {
                pending,
                shutdown: decision,
                uncertain: true,
                ..Health::default()
            };
            health.record_shutdown(&recording.log, 130);
            let rows = recording.release();
            assert_eq!(rows.len(), 3);
            assert_eq!(rows[1]["scope"], "summary");
            assert_eq!(rows[1]["rows_total"], 0);
            assert_eq!(rows[1]["pending_state"], state);
            assert_eq!(rows[1]["pending_count"], serde_json::json!(count));
            assert_eq!(rows[1]["uncertain"], true);
            assert!(rows[1].get("dispatch_id").is_none());
            assert!(!rows[1].to_string().contains("private detail"));
        }
    }
}

//! Keep full structured evidence. Only the rendering is lossy.
use super::diagnostics::MAX_BYTES;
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
                self.merge(r.clone()).returned = true;
            }
        }
        self.shutdown = Some(outcome);
    }

    pub fn reconcile(&mut self, snapshot: Snapshot) {
        self.pending = Some(snapshot.pending);
        for r in snapshot.reports {
            self.merge(r).session = true;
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
}

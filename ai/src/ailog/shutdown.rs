//! Bounded evidence from the embedded host's final custody snapshot.
use super::{AiLogger, Storage};

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShutdownDecision {
    Drained,
    Outstanding,
    Unknown,
}

#[derive(Clone, Copy)]
pub enum ShutdownPending {
    Count(usize),
    AccountingFault,
    Unknown,
}

#[derive(Clone, Copy)]
pub struct ShutdownSummary {
    pub original_status: i32,
    pub decision: ShutdownDecision,
    pub pending: ShutdownPending,
    pub uncertain: bool,
    pub rows_total: usize,
    pub rows_admitted: usize,
}

#[derive(Default)]
pub struct ShutdownRow<'a> {
    pub ordinal: usize,
    pub dispatch_id: u64,
    pub execution_id: Option<u64>,
    pub custody_id: Option<u64>,
    pub origin: Option<(u64, u64)>,
    pub returned: bool,
    pub session: bool,
    pub returned_execution_id: Option<u64>,
    pub session_execution_id: Option<u64>,
    pub resource_execution_id: Option<u64>,
    pub hold_execution_id: Option<u64>,
    pub worker_execution_id: Option<u64>,
    pub hold_stage: Option<&'a str>,
    pub worker_stage: Option<&'a str>,
    pub worker_reason: Option<&'a str>,
    pub in_flight: Option<bool>,
    pub terminal: Option<&'a crate::exec::RetirementSummary>,
    pub phase: Option<&'a str>,
    pub attempts: Option<u32>,
    pub age_ms: Option<u64>,
    pub leader_exit_known: Option<bool>,
    pub live_members: Option<usize>,
    pub unreclaimed: Option<bool>,
    pub owner: Option<&'a str>,
    pub operation: Option<&'a str>,
    pub panicked: Option<bool>,
    pub charged: Option<bool>,
    pub evicted: Option<bool>,
    pub acquisition_unknown: Option<bool>,
    pub last_error: Option<&'a str>,
}

pub enum ExecutionShutdown<'a> {
    Row(ShutdownRow<'a>),
    Summary(ShutdownSummary),
}

impl AiLogger {
    /// Freeze ordinary offers at the custody cutoff and try to reserve a
    /// summary within the existing lifecycle credits.
    pub fn begin_execution_shutdown(&self) {
        if let Storage::Embedded(producer) = &self.storage {
            producer.begin_shutdown()
        }
    }

    /// Only reports admission. The final receipt covers the writer's flush.
    pub fn execution_shutdown(&self, record: ExecutionShutdown<'_>) -> bool {
        let Storage::Embedded(producer) = &self.storage else {
            return false;
        };
        match record {
            ExecutionShutdown::Row(row) => producer.shutdown_row(row),
            ExecutionShutdown::Summary(summary) => producer.shutdown_summary(summary),
        }
    }

    /// Look up the Session-native origin from a committed dispatch claim,
    /// including a scheduled worker that has yet to enter its first offer.
    pub fn execution_origin(&self, execution: u64, dispatch: u64) -> Option<(u64, u64)> {
        match &self.storage {
            Storage::Embedded(producer) => producer.execution_origin(execution, dispatch),
            Storage::Sync(_) => None,
        }
    }
}

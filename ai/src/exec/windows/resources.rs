//! Windows resource measurement, checked sizing and pre-spawn admission.
//!
//! This module owns one point-in-time exact system-commit snapshot measured
//! before custody reservation and process creation. The snapshot is advisory:
//! it is not reserved machine capacity and another process may consume
//! headroom immediately after it is taken. Custody capacity remains a
//! separate ownership-accounting bound. The sized limits are installed on the
//! private Job Object before process creation or execution and remain with
//! the lease through settlement and retained custody.
//!
//! The single internal policy value holds candidate verification inputs, not
//! approved product defaults. Final values require explicit owner approval;
//! there is no configuration or profile surface.

use super::native::{query_system_commit, SystemCommitCounters};
#[cfg(test)]
use super::test_seams;

const MIB: u64 = 1024 * 1024;

/// Candidate verification inputs from the accepted host-safety plan. These are
/// not approved production defaults; missing approval blocks host enablement.
pub(super) const ACTIVE_PROCESS_LIMIT_CANDIDATE: u32 = 256;
pub(super) const COMMIT_ADMISSION_FLOOR_BYTES_CANDIDATE: u64 = 1024 * MIB;
pub(super) const JOB_COMMIT_CAP_BYTES_CANDIDATE: u64 = 16 * 1024 * MIB;

/// One internal Windows resource policy value. No profile or runtime tuning
/// surface exists; tests substitute small limits through test-only seams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WindowsResourcePolicy {
    pub(super) active_process_limit: u32,
    pub(super) commit_admission_floor: u64,
    pub(super) job_commit_cap: Option<u64>,
}

/// Candidate operating limits sized from the measured snapshot. The lease
/// submits these exact values to the private Job Object before assignment and
/// resume; callers never recompute them. Windows `JobMemoryLimit` readback and
/// enforcement are page-granular: an exact odd-page submitted commit limit can
/// read back lower after the OS rounds the effective limit down to whole pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SizedResourceLimits {
    pub(super) active_process_limit: u32,
    pub(super) job_commit_limit: u64,
}

/// The single candidate policy used by production executors unless a
/// test-only seam substitutes deliberately small values.
pub(super) const CANDIDATE_RESOURCE_POLICY: WindowsResourcePolicy = WindowsResourcePolicy {
    active_process_limit: ACTIVE_PROCESS_LIMIT_CANDIDATE,
    commit_admission_floor: COMMIT_ADMISSION_FLOOR_BYTES_CANDIDATE,
    job_commit_cap: Some(JOB_COMMIT_CAP_BYTES_CANDIDATE),
};

/// A measured Windows system-commit snapshot in bytes. Fields are private to
/// the executor; the snapshot is an admission input, never a claimed usage
/// measurement for a job or process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SystemCommitSnapshot {
    pub(super) page_size: u64,
    pub(super) commit_total_bytes: u64,
    pub(super) commit_limit_bytes: u64,
    pub(super) available_commit_bytes: u64,
}

/// The measured snapshot and the candidate limits sized from that same
/// snapshot. Carrying both ensures admission and ceiling calculation never
/// perform a second measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AdmittedResourcePlan {
    pub(super) snapshot: SystemCommitSnapshot,
    pub(super) limits: SizedResourceLimits,
}

impl SystemCommitSnapshot {
    /// Convert exact page counters with checked arithmetic. An invalid page
    /// size, inverted counter relationship or overflow fails closed.
    pub(super) fn from_counters(counters: SystemCommitCounters) -> Result<Self, String> {
        if counters.page_size == 0 {
            return Err(
                "Windows system commit measurement returned an invalid zero page size; \
                 execution refused before spawn"
                    .to_string(),
            );
        }
        if counters.commit_total_pages > counters.commit_limit_pages {
            return Err(format!(
                "Windows system commit counters are inconsistent (total {} pages exceeds limit {} pages); \
                 execution refused before spawn",
                counters.commit_total_pages, counters.commit_limit_pages
            ));
        }
        let page_size = counters.page_size;
        let commit_total_bytes = counters
            .commit_total_pages
            .checked_mul(page_size)
            .ok_or_else(|| {
                "Windows system commit total page arithmetic overflowed; execution refused before spawn"
                    .to_string()
            })?;
        let commit_limit_bytes = counters
            .commit_limit_pages
            .checked_mul(page_size)
            .ok_or_else(|| {
                "Windows system commit limit page arithmetic overflowed; execution refused before spawn"
                    .to_string()
            })?;
        let available_commit_bytes = commit_limit_bytes.checked_sub(commit_total_bytes).ok_or_else(
            || {
                "Windows system commit headroom subtraction underflowed; execution refused before spawn"
                    .to_string()
            },
        )?;
        Ok(Self {
            page_size,
            commit_total_bytes,
            commit_limit_bytes,
            available_commit_bytes,
        })
    }
}

impl WindowsResourcePolicy {
    fn validate(&self) -> Result<(), String> {
        if self.active_process_limit == 0 {
            return Err(
                "Windows resource policy has an invalid zero active-process limit; \
                 execution refused before spawn"
                    .to_string(),
            );
        }
        if self.commit_admission_floor == 0 {
            return Err(
                "Windows resource policy has an invalid zero commit admission floor; \
                 execution refused before spawn"
                    .to_string(),
            );
        }
        if matches!(self.job_commit_cap, Some(0)) {
            return Err(
                "Windows resource policy has an invalid zero job commit cap; \
                 execution refused before spawn"
                    .to_string(),
            );
        }
        Ok(())
    }

    /// Pure sizing policy over one measured snapshot. Refuses below the
    /// admission floor, on an invalid policy, or when the derived ceiling is
    /// unusable. There is no lower clamp on the ceiling.
    pub(super) fn size(&self, snapshot: SystemCommitSnapshot) -> Result<AdmittedResourcePlan, String> {
        self.validate()?;
        if snapshot.available_commit_bytes < self.commit_admission_floor {
            return Err(format!(
                "Windows available commit {} bytes ({} MiB) is below the admission floor \
                 of {} bytes ({} MiB); execution refused before spawn",
                snapshot.available_commit_bytes,
                snapshot.available_commit_bytes / MIB,
                self.commit_admission_floor,
                self.commit_admission_floor / MIB,
            ));
        }
        // Candidate ceiling: exact half of the measured available commit,
        // optionally capped. This is the exact byte value submitted to the job;
        // Windows may round the effective JobMemoryLimit readback down to a
        // page boundary. No lower clamp; an admitted 1 GiB floor is >= 512 MiB.
        let half = snapshot.available_commit_bytes / 2;
        let job_commit_limit = match self.job_commit_cap {
            Some(cap) => half.min(cap),
            None => half,
        };
        if job_commit_limit == 0 {
            return Err(format!(
                "Windows available commit {} bytes produced an unusable zero job commit ceiling; \
                 execution refused before spawn",
                snapshot.available_commit_bytes
            ));
        }
        Ok(AdmittedResourcePlan {
            snapshot,
            limits: SizedResourceLimits {
                active_process_limit: self.active_process_limit,
                job_commit_limit,
            },
        })
    }
}

/// The one policy value owned by a Windows executor. Test builds may
/// substitute deliberately small limits through the shared test seam.
pub(super) fn configured_policy() -> WindowsResourcePolicy {
    #[cfg(test)]
    {
        test_seams::resource_policy(CANDIDATE_RESOURCE_POLICY)
    }
    #[cfg(not(test))]
    {
        CANDIDATE_RESOURCE_POLICY
    }
}

/// Measure exact system commit once and apply admission/sizing to that same
/// snapshot. Query failure, invalid counters, refusal or an unusable ceiling
/// all return a fail-closed pre-spawn reason.
pub(super) fn measure_system_commit() -> Result<SystemCommitSnapshot, String> {
    match query_system_commit() {
        Ok(counters) => SystemCommitSnapshot::from_counters(counters),
        Err(code) => Err(format!(
            "Windows system commit measurement failed (Win32 error {code}); \
             execution refused before spawn"
        )),
    }
}

pub(super) fn measure_and_admit(
    policy: &WindowsResourcePolicy,
) -> Result<AdmittedResourcePlan, String> {
    let snapshot = measure_system_commit()?;
    policy.size(snapshot)
}


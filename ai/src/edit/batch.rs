//! Prepare and publish a list of exact replacements in request order.

use std::io::{self, Write as _};
use std::path::Path;

use serde::Serialize;

use super::target::{Snapshot, Stage};
use super::{diagnostic, AppliedEdit, ExactEdit, Phase, Splice, WriteFailure};
use crate::client::ToolStatus;

const BYTE_BUDGET: usize = 64 * 1024 * 1024;
const PATH_BUDGET: usize = 160;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Succeeded,
    Refused,
    Failed,
    Partial,
}

#[derive(Serialize)]
struct Row {
    index: usize,
    path: String,
    #[serde(flatten)]
    disposition: Disposition,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Disposition {
    Committed {
        #[serde(flatten)]
        summary: WriteSummary,
    },
    Failed {
        phase: Phase,
        reason: &'static str,
    },
    NotAttempted,
}

#[derive(Serialize)]
#[serde(untagged)]
enum WriteSummary {
    Replace { replacements: usize },
    Create { bytes: usize },
}

#[derive(Serialize)]
pub(crate) struct BatchReport {
    op: &'static str,
    status: Status,
    files: Vec<Row>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    cleanup_failed: Vec<usize>,
    #[serde(skip)]
    message: String,
    #[serde(skip)]
    diagnostic: String,
}

impl BatchReport {
    fn new(files: &[ExactEdit]) -> Self {
        Self::for_paths(
            "replace",
            files.iter().map(|edit| edit.path.as_str()),
            "Applied exact replacements.",
        )
    }

    fn for_create(path: &str) -> Self {
        Self::for_paths("create", std::iter::once(path), "Created the file.")
    }

    fn for_paths<'a>(
        op: &'static str,
        paths: impl Iterator<Item = &'a str>,
        message: &str,
    ) -> Self {
        Self {
            op,
            status: Status::Succeeded,
            files: paths
                .enumerate()
                .map(|(offset, path)| Row {
                    index: offset + 1,
                    path: display_path(path),
                    disposition: Disposition::NotAttempted,
                })
                .collect(),
            cleanup_failed: Vec::new(),
            message: message.into(),
            diagnostic: String::new(),
        }
    }

    pub(crate) fn custody_refusal(files: &[ExactEdit]) -> Self {
        Self::new(files).refuse_custody()
    }

    pub(crate) fn create_custody_refusal(path: &str) -> Self {
        Self::for_create(path).refuse_custody()
    }

    fn refuse_custody(mut self) -> Self {
        self.status = Status::Refused;
        self.message = "Earlier shell custody or cleanup is unresolved. No files were written. Wait for settlement before retrying.".into();
        self
    }

    pub(super) fn created(path: &str, bytes: usize) -> Self {
        let mut report = Self::for_create(path);
        report.files[0].disposition = Disposition::Committed {
            summary: WriteSummary::Create { bytes },
        };
        report
    }

    pub(super) fn create_failure(path: &str, failure: WriteFailure) -> Self {
        let mut report = Self::for_create(path);
        report.mark_failed(0, failure);
        report.message = "No new file was published.".into();
        report
    }

    pub(crate) fn status(&self) -> ToolStatus {
        match self.status {
            Status::Succeeded => ToolStatus::Succeeded,
            Status::Refused => ToolStatus::Refused,
            Status::Failed | Status::Partial => ToolStatus::Failed,
        }
    }

    pub(crate) fn text(&self) -> String {
        let mut text = serde_json::to_string(self).expect("batch report serializes");
        text.pop(); // The final object delimiter. Append model-only diagnostics.
        text.push_str(",\"message\":");
        let available = diagnostic::LIMIT - text.len() - 1;
        let full = serde_json::to_string(&format!("{} {}", self.message, self.diagnostic))
            .expect("message serializes");
        if !self.diagnostic.is_empty() && full.len() <= available {
            text.push_str(&full);
        } else {
            let first_line = self.diagnostic.lines().next().unwrap_or("");
            let short = if first_line.is_empty() {
                self.message.clone()
            } else {
                format!("{} {}", self.message, diagnostic::escaped(first_line, 240))
            };
            let short = serde_json::to_string(&short).expect("message serializes");
            if short.len() <= available {
                text.push_str(&short);
            } else {
                text.push_str(&serde_json::to_string(&self.message).expect("message serializes"));
            }
        }
        text.push('}');
        debug_assert!(text.len() <= diagnostic::LIMIT);
        text
    }

    fn mark_committed(&mut self, offset: usize, edit: &ExactEdit) {
        self.files[offset].disposition = Disposition::Committed {
            summary: WriteSummary::Replace {
                replacements: edit.edits.len(),
            },
        };
    }

    fn mark_failed(&mut self, offset: usize, failure: WriteFailure) {
        if failure.cleanup_failed {
            self.cleanup_failed.push(offset + 1);
        }
        self.files[offset].disposition = Disposition::Failed {
            phase: failure.phase,
            reason: failure.reason,
        };
        let written = self
            .files
            .iter()
            .filter(|row| matches!(row.disposition, Disposition::Committed { .. }))
            .count();
        self.status = if written != 0 {
            Status::Partial
        } else if failure.phase == Phase::Validate
            || matches!(failure.reason, "snapshot_changed" | "destination_exists")
        {
            Status::Refused
        } else {
            Status::Failed
        };
        let unfinished = self
            .files
            .iter()
            .filter(|row| !matches!(row.disposition, Disposition::Committed { .. }))
            .map(|row| row.index.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        self.message = if written == 0 {
            format!(
                "File {} did not commit. No destination was written. Resolve the failure, reread, then retry unfinished indices {unfinished}.",
                offset + 1,
            )
        } else {
            format!(
                "File {} did not commit. Earlier committed files remain. Resolve the failure, reread, then retry only unfinished indices {unfinished}.",
                offset + 1,
            )
        };
        self.diagnostic = failure.message;
    }
}

fn display_path(path: &str) -> String {
    let mut display = String::new();
    let mut json_len = 0;
    for ch in path.chars() {
        let len = if ch.is_control() {
            ch.escape_default().count() + 1 // Include the escaped backslash in JSON.
        } else {
            ch.len_utf8() + usize::from(matches!(ch, '"' | '\\'))
        };
        if json_len + len > PATH_BUDGET - "…".len() {
            display.push('…');
            break;
        }
        if ch.is_control() {
            display.extend(ch.escape_default());
        } else {
            display.push(ch);
        }
        json_len += len;
    }
    display
}

struct Prepared {
    target: Snapshot,
    changes: Splice,
}

pub(crate) fn apply(
    files: &[ExactEdit],
    base: Option<&Path>,
    committed: impl FnMut(usize, &ExactEdit, &AppliedEdit),
) -> BatchReport {
    apply_with(files, base, committed, |_, _| Ok(()))
}

fn apply_with(
    files: &[ExactEdit],
    base: Option<&Path>,
    mut committed: impl FnMut(usize, &ExactEdit, &AppliedEdit),
    mut checkpoint: impl FnMut(Phase, usize) -> io::Result<()>,
) -> BatchReport {
    let mut report = BatchReport::new(files);
    if let [edit] = files {
        match edit.apply_detailed(base, |file, bytes| file.write_all(bytes), || {}) {
            Ok(applied) => {
                report.mark_committed(0, edit);
                committed(1, edit, &applied);
            }
            Err(error) => report.mark_failed(0, error),
        }
        return report;
    }

    let mut prepared: Vec<Prepared> = Vec::with_capacity(files.len());
    let mut remaining = BYTE_BUDGET;
    for (offset, edit) in files.iter().enumerate() {
        let result = (|| {
            let target = Snapshot::read_bounded(&edit.path, base, remaining)
                .map_err(|error| WriteFailure::target(Phase::Validate, error))?;
            if let Some(duplicate) = prepared
                .iter()
                .position(|item| item.target.same_destination(&target))
            {
                return Err(WriteFailure::new(
                    Phase::Validate,
                    "duplicate_identity",
                    format!("Files {} and {} name the same destination. Combine their pairs in one entry.", duplicate + 1, offset + 1),
                ));
            }
            if !target.supports_batch_publication() {
                return Err(WriteFailure::new(
                    Phase::Validate,
                    "unsupported_publication",
                    "This filesystem's rename behavior is unsupported for lists with multiple files. Use a supported local directory or edit files separately.".into(),
                ));
            }
            remaining -= target.bytes.len();
            let changes =
                edit.bounded_replacement_bytes(&target.path, &target.bytes, Some(remaining))?;
            remaining -= changes.0.len();
            Ok(Prepared { target, changes })
        })();
        match result {
            Ok(item) => prepared.push(item),
            Err(error) => {
                report.mark_failed(offset, error);
                return report;
            }
        }
    }

    let mut stages: Vec<Stage> = Vec::with_capacity(files.len());
    let result = (|| {
        for (offset, item) in prepared.iter_mut().enumerate() {
            let err = |error| (offset, WriteFailure::target(Phase::Stage, error));
            stages.push(item.target.stage().map_err(err)?);
            if !item.target.supports_batch_stage(&stages[offset]) {
                return Err((offset, WriteFailure::new(
                    Phase::Stage, "unsupported_publication",
                    "The staging file is no longer beside the target on a supported volume. Reread the path before retrying.".into(),
                )));
            }
            checkpoint(Phase::Stage, offset + 1)
                .map_err(|error| (offset, fixture_error(Phase::Stage, error)))?;
            item.target
                .finalize_stage(&mut stages[offset], &item.changes.0, |file, bytes| {
                    file.write_all(bytes)
                })
                .map_err(err)?;
        }

        for (offset, item) in prepared.iter().enumerate() {
            checkpoint(Phase::Recheck, offset + 1)
                .map_err(|error| (offset, fixture_error(Phase::Recheck, error)))?;
            item.target
                .recheck()
                .map_err(|error| (offset, WriteFailure::target(Phase::Recheck, error)))?;
        }

        for (offset, item) in prepared.into_iter().enumerate() {
            checkpoint(Phase::Publish, offset + 1)
                .map_err(|error| (offset, fixture_error(Phase::Publish, error)))?;
            item.target
                .recheck()
                .map_err(|error| (offset, WriteFailure::target(Phase::Recheck, error)))?;
            let (path, before) = item
                .target
                .publish(&mut stages[offset])
                .map_err(|error| (offset, WriteFailure::target(Phase::Publish, error)))?;
            let (after, spans) = item.changes;
            let applied = AppliedEdit {
                path,
                before,
                after,
                spans,
            };
            report.mark_committed(offset, &files[offset]);
            committed(offset + 1, &files[offset], &applied);
        }
        Ok(())
    })();
    if let Err((offset, failure)) = result {
        for (offset, stage) in stages.iter_mut().enumerate() {
            if stage.cleanup().is_err() {
                report.cleanup_failed.push(offset + 1);
            }
        }
        report.mark_failed(offset, failure);
    }
    report
}

fn fixture_error(phase: Phase, error: io::Error) -> WriteFailure {
    let reason = if error.kind() == io::ErrorKind::PermissionDenied {
        "permission_denied"
    } else {
        "io"
    };
    WriteFailure::new(phase, reason, error.to_string())
}

#[cfg(test)]
mod tests;

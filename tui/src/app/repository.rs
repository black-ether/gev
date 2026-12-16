//! Editor-side repository metadata lifecycle and bar presentation
//! (L4.3c.1).
//!
//! Collection runs on a worker thread; the event loop polls for
//! the result without ever blocking input. Renders never run Git
//! commands and never trigger collection themselves.

use std::time::{Duration, Instant};

use ratatui::text::Line;

use crate::repo::RepositoryMetadata;

use super::{Model, render};

/// How often an idle event loop asks for a fresh collection so
/// external repository changes (agents, other terminals) are
/// noticed. The poll is backgrounded and bounded.
const REPO_POLL_INTERVAL: Duration = Duration::from_secs(2);

impl Model {
    /// Request a repository refresh (opening, save, reload,
    /// document switch). The collection itself runs on the next
    /// poll, on a worker thread.
    pub(super) fn mark_repo_dirty(&mut self) {
        self.repo_dirty = true;
    }

    /// Whether the dedicated repository bar occupies its row:
    /// the Show/Hide preference is on and repository metadata is
    /// available. Hiding the bar (or having no repository) makes
    /// this false, so the layout reclaims the row.
    pub(super) fn repo_bar_shown(&self) -> bool {
        self.repo_bar_enabled && self.repo.is_some()
    }

    /// The repository bar's text for `width` columns. The full
    /// metadata stays on the model; narrow widths only truncate
    /// the presentation.
    pub(super) fn repo_bar_text(&self, width: usize) -> String {
        let Some(meta) = &self.repo else {
            return String::new();
        };
        let mut segments: Vec<String> = vec![
            meta.name.clone(),
            meta.branch_label(),
            meta.short_head()
                .unwrap_or_else(|| "no commit".to_string()),
            meta.file_status.state.label().to_string(),
        ];
        // An unsaved editor buffer is a separate presentation
        // fact from the file's Git working-tree status: the
        // Git segment above comes from the last collection,
        // this segment from the live edit buffer.
        if self.edit.as_ref().is_some_and(|edit| edit.dirty) {
            segments.push("unsaved buffer".to_string());
        }
        let full = segments.join(" · ");
        render::truncate_middle(&full, width)
    }

    pub(super) fn repo_bar_line(&self, width: usize) -> Line<'static> {
        Line::from(self.repo_bar_text(width))
    }

    /// Show/Hide the repository bar through the existing editor
    /// settings mechanism: the preference lands in `state.toml`
    /// (`repo_bar`) via the viewer-owner transaction, and the
    /// layout row is reclaimed immediately when hidden.
    pub(super) fn toggle_repo_bar(&mut self) {
        self.repo_bar_enabled = !self.repo_bar_enabled;
        self.status = Some(format!(
            "repository bar: {}",
            if self.repo_bar_enabled { "on" } else { "off" }
        ));
        self.persist_state();
    }

    /// Apply one collection result, emitting the additive
    /// `repository_update` recording event only when the
    /// recorded value actually changed. Metadata stays separate
    /// from the conversation title and native session identity.
    fn apply_repo_metadata(&mut self, metadata: Option<RepositoryMetadata>) {
        if self.repo == metadata {
            return;
        }
        self.repo = metadata;
        if let Some(log) = self.ai.session.logger() {
            log.repository_update(self.repo.as_ref().map(|meta| meta.to_json()));
        }
    }

    /// Drain a finished background collection and, when due or
    /// requested, start the next one. Never runs Git commands on
    /// the calling thread and never blocks.
    pub(super) fn poll_repo_metadata(&mut self) {
        if self.repo_rx.is_some() {
            let received = match self.repo_rx.as_ref().map(|rx| rx.try_recv()) {
                Some(Ok(value)) => Some(Some(value)),
                Some(Err(std::sync::mpsc::TryRecvError::Empty)) => None,
                Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) | None => {
                    Some(Some((self.repo_generation, None)))
                }
            };
            if let Some(Some((generation, metadata))) = received {
                self.repo_rx = None;
                self.repo_inflight = false;
                self.repo_last_refresh = Some(Instant::now());
                if generation == self.repo_generation {
                    self.apply_repo_metadata(metadata);
                } else {
                    self.repo_dirty = true;
                }
            }
        }
        if self.repo_inflight {
            return;
        }
        // Throttled external-change detection. A pending explicit
        // request (open/save/reload) bypasses the interval.
        if !self.repo_dirty {
            let due = self
                .repo_last_refresh
                .map_or(true, |at| at.elapsed() >= REPO_POLL_INTERVAL);
            if due {
                self.repo_dirty = true;
            }
        }
        if self.repo_dirty {
            self.repo_dirty = false;
            self.repo_generation = self.repo_generation.wrapping_add(1);
            let generation = self.repo_generation;
            let path = self.path.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            self.repo_rx = Some(rx);
            self.repo_inflight = true;
            self.repo_last_refresh = Some(Instant::now());
            std::thread::spawn(move || {
                let metadata = crate::repo::collect(&path);
                let _ = tx.send((generation, metadata));
            });
        }
    }

    /// Test helper: poll until the initial/requested collection
    /// completes (bounded wait; never used by the event loop).
    #[cfg(test)]
    pub(crate) fn wait_for_repo_metadata(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.poll_repo_metadata();
            if !self.repo_inflight && !self.repo_dirty {
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

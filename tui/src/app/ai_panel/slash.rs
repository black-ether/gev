//! Local slash commands (C3.1): command-shape detection, the
//! suggestion list and its rendering, and execution. Split
//! out of `ai_panel.rs`; the panel keeps the input and the
//! key dispatch.

use super::*;
use super::settings::SettingId;
use super::providers::test_arm_essential;
use super::providers::test_arm_pinned;

impl Model {
    /// Whether the input is command-shaped (C3.1):
    /// a single whitespace-free token beginning with
    /// `/`. Anything else — an empty input, text not
    /// starting with `/`, text containing whitespace
    /// (a pasted multi-line message lands here: its
    /// newlines already became spaces), a `/`
    /// anywhere else — is ordinary chat text with
    /// its existing behavior.
    pub(super) fn cmd_shaped(&self) -> bool {
        self.ai.input.starts_with('/')
            && !self.ai.input.chars().any(char::is_whitespace)
    }

    /// The current command suggestions, when they
    /// should be visible: command-shaped input that
    /// Esc has not dismissed for this text. An empty
    /// result is the visible no-match state, not
    /// hidden suggestions.
    pub(in crate::app) fn cmd_suggestions(&self) -> Option<Vec<&'static commands::CommandSpec>> {
        // The settings view (C3.2) replaces the
        // suggestion area while open, and its prompt
        // edit owns the input: no command mode then.
        if self.ai.settings.is_some() {
            return None;
        }
        if !self.cmd_shaped() || self.ai.cmd_dismissed {
            return None;
        }
        Some(commands::search(&self.ai.input[1..]))
    }

    /// The highlighted suggestion, its index clamped
    /// to the current result list.
    pub(super) fn cmd_highlighted(&self) -> Option<&'static commands::CommandSpec> {
        let hits = self.cmd_suggestions()?;
        if hits.is_empty() {
            return None;
        }
        let at = self.ai.cmd_selected.min(hits.len() - 1);
        Some(hits[at])
    }

    /// Execute a resolved local command (C3.1). The
    /// caller has established the command is exact —
    /// a highlighted suggestion or a whole-token
    /// resolution; a partial query never reaches
    /// here. Dispatch goes through the existing
    /// operations, and a local command never itself
    /// dispatches a chat completion: no send, no
    /// history entry, no AI turn record (the
    /// revised network contract, E1/B3 — network
    /// operations belonging to the invoked
    /// operation itself, like the model selector's
    /// `GET /models` discovery fetch, remain that
    /// operation's own). While a request is streaming
    /// no command executes (the input is kept) — the
    /// panel's active-turn restriction, worded as
    /// the switcher dropdown's streaming refusal is.
    pub(super) fn ai_execute_command(&mut self, id: CommandId) {
        if self.ai.streaming() {
            // The refusal is mirrored into
            // `cmd_notice` (E1/B4): the transcript
            // notice alone would land behind the
            // suggestion area that replaces it.
            let text =
                "local commands are unavailable while a request is streaming — Esc cancels the stream first"
                    .to_string();
            // The suggestion-area mirror leads with
            // the essential action (E2 blocker), so
            // the route survives in the area's first
            // rows at constrained sizes; the
            // transcript keeps the full wording.
            self.ai.cmd_notice = Some(
                "Esc twice to cancel stream · commands unavailable while streaming".to_string(),
            );
            self.ai_notice(text);
            return;
        }
        // The command consumes the input.
        self.ai.input.clear();
        self.ai.input_cursor = 0;
        self.ai.cmd_selected = 0;
        self.ai.cmd_dismissed = false;
        self.ai.cmd_notice = None;
        self.ai.cmd_navigated = false;
        self.ai.cmd_completed = false;
        match id {
            CommandId::Model => self.ai_toggle_model_dropdown(),
            CommandId::Provider => self.ai_toggle_dropdown(),
            CommandId::Clear => {
                self.clear_ai_conversation();
                self.ai_notice("conversation cleared".to_string());
            }
            CommandId::Settings => self.open_settings(None),
            CommandId::SettingsProfile => self.open_settings(Some(SettingId::Profile)),
            CommandId::SettingsProvider => {
                self.open_settings(Some(SettingId::Provider));
                self.ai_toggle_dropdown();
            }
            CommandId::SettingsModel => {
                self.open_settings(Some(SettingId::Model));
                self.ai_toggle_model_dropdown();
            }
            CommandId::SettingsContext => self.open_settings(Some(SettingId::Context)),
            CommandId::SettingsNeed => self.open_settings(Some(SettingId::Need)),
            CommandId::SettingsPrompt => self.open_settings(Some(SettingId::Prompt)),
            CommandId::SettingsTheme => self.open_settings(Some(SettingId::Theme)),
            CommandId::SettingsCompact => self.open_settings(Some(SettingId::Compact)),
            CommandId::SettingsChrome => self.open_settings(Some(SettingId::ChromeBar)),
            CommandId::SettingsGit => self.open_settings(Some(SettingId::RepoBar)),
            CommandId::SettingsKeyboard => {
                self.open_settings(Some(SettingId::Keyboard));
                self.open_shortcut_grid();
            }
        }
    }

    /// Enter on a command-shaped input (C3.1):
    /// execute the exact command the whole input
    /// names, or the highlighted suggestion. An
    /// unmatched command-shaped input is refused
    /// locally with the literal-send route named —
    /// it never silently becomes a provider request,
    /// and the input is preserved.
    ///
    /// Destructive commands (E1 corrective round,
    /// Jojo's ruling) execute from a partial input
    /// only when the user explicitly navigated the
    /// suggestions or completed with Tab: an
    /// automatically highlighted partial match
    /// alone is not enough. An exact destructive
    /// command executes directly — no confirmation
    /// dialog. Refusals are mirrored into
    /// `cmd_notice` so they render in the
    /// suggestion area immediately (E1/B4).
    pub(super) fn ai_command_enter(&mut self) {
        // Route (a): an exact whole-token match
        // executes (B1-strict resolution: malformed
        // tokens never reach this branch) — with one
        // exception (C3.2, C3.1's deferred concern):
        // an EXPLICITLY highlighted suggestion, one
        // the user navigated to with ↑/↓, must not
        // lose to a different exact textual match.
        // When the user navigated and the highlight
        // names a different command than the exact
        // token, the highlighted route below decides
        // (including its destructive gate).
        let exact = commands::resolve(&self.ai.input);
        let highlight_wins = self.ai.cmd_navigated
            && matches!(self.cmd_highlighted(), Some(spec) if Some(spec.id) != exact);
        if !highlight_wins {
            if let Some(id) = exact {
                self.ai_execute_command(id);
                return;
            }
        }
        match self.cmd_highlighted() {
            Some(spec)
                if !spec.destructive
                    || self.ai.cmd_navigated
                    || self.ai.cmd_completed =>
            {
                let id = spec.id;
                self.ai_execute_command(id);
            }
            Some(spec) => {
                let text = format!(
                    "{} is destructive — an automatically highlighted match is not enough: type the full {}, select it with ↑↓, or complete it with Tab, then press Enter",
                    spec.path, spec.path
                );
                // The suggestion-area mirror is
                // worded compactly (E1/B4): at
                // narrow widths its essential route
                // must survive wrapping in the few
                // rows the area has.
                self.ai.cmd_notice = Some(format!(
                    "{} is destructive · type fully, ↑↓-select or Tab-complete, then Enter",
                    spec.path
                ));
                self.ai_notice(text);
            }
            None => {
                let text = format!(
                    "unknown command {:?} — Esc dismisses command mode; with it dismissed, Enter sends the text as an ordinary message",
                    self.ai.input
                );
                self.ai.cmd_notice = Some(
                    "unknown command · Esc, then Enter to send literally".to_string(),
                );
                self.ai_notice(text);
            }
        }
    }

    /// The command suggestions' display lines
    /// (C3.1): one row per suggestion showing the
    /// canonical path only (C3.2 UX revision — no
    /// header, no descriptions; descriptions stay
    /// internal to search), the highlighted row
    /// in the dropdown's selected style, windowed
    /// around the highlighted row and bounded by
    /// the transcript height exactly as the switcher
    /// dropdown's lines are. The no-match state is
    /// short muted lines naming the literal-send
    /// route; an armed Ctrl+T test's charge
    /// disclosure and the latest refusal notice
    /// render as their own rows on top (E1/B2/B4).
    /// No mouse hits: the suggestions are
    /// keyboard-driven.
    pub(super) fn ai_command_lines(
        &self,
        ui: &crate::theme::UiTheme,
        width: usize,
    ) -> Vec<Line<'static>> {
        let muted = Style::default().fg(Color::DarkGray);
        let arm_style = Style::default()
            .fg(ui.accent)
            .add_modifier(Modifier::BOLD);
        let selected_style = Style::default().fg(Color::Black).bg(ui.accent);
        // Every logical line is wrapped at the
        // panel width (E1/B4): a line the terminal
        // truncates mid-instruction is feedback the
        // user never receives.
        fn wrapped(rows: &mut Vec<Line<'static>>, text: &str, style: Style, width: usize) {
            for seg in render::wrap_text(text, width.max(1)) {
                rows.push(Line::from(Span::styled(seg, style)));
            }
        }
        // The feedback rows are PINNED (E1/B2/B4):
        // they render first and are never windowed
        // away by the suggestion rows below, because
        // feedback the area's windowing scrolls past
        // is feedback the user never sees.
        let mut pinned: Vec<Line<'static>> = Vec::new();
        // An armed connection test shows its charge
        // disclosure HERE, as the switcher
        // dropdown's arm line does: the transcript
        // notice sits behind the suggestion area
        // that replaces it.
        let visible = self.ai.last_visible.max(1);
        let mut arm_essential_rows = 0;
        if let Some(name) = &self.ai.test_arm {
            let key_label = self.test_arm_key_label();
            arm_essential_rows =
                render::wrap_text(&test_arm_essential(&key_label, name), width.max(1)).len();
            wrapped(&mut pinned, &test_arm_pinned(&key_label, name), arm_style, width);
        }
        // The latest refusal notice, visible
        // immediately while command mode is active.
        if let Some(notice) = &self.ai.cmd_notice {
            let notice = notice.clone();
            let mut notice_rows: Vec<Line<'static>> = Vec::new();
            wrapped(&mut notice_rows, &notice, arm_style, width);
            // When the rows run out, the arm's
            // supplementary tail yields before the
            // refusal does (E2 blocker): the arm
            // keeps its essential rows, its
            // explanation tail is dropped, and the
            // refusal renders after it.
            if pinned.len() + notice_rows.len() > visible && pinned.len() > arm_essential_rows {
                pinned.truncate(arm_essential_rows);
            }
            pinned.extend(notice_rows);
        }
        let pinned_shown = pinned.len().min(visible);
        let body_visible = visible - pinned_shown;
        let mut rows: Vec<Line<'static>> =
            pinned.into_iter().take(pinned_shown).collect();
        if body_visible == 0 {
            return rows;
        }
        let hits = commands::search(&self.ai.input[1..]);
        if hits.is_empty() {
            // The no-match state as short separate
            // lines (E1/B4): the single long line
            // truncated at narrow widths before its
            // literal-send half.
            let mut body: Vec<Line<'static>> = Vec::new();
            wrapped(
                &mut body,
                &format!(" no commands match {:?}", self.ai.input),
                muted,
                width,
            );
            // The literal-send route comes before
            // the Esc line (E2 blocker): at heights
            // where only the first body rows render,
            // the essential way out is the one that
            // must survive.
            wrapped(
                &mut body,
                " Esc, then Enter to send literally",
                muted,
                width,
            );
            wrapped(&mut body, " Esc dismisses command mode", muted, width);
            rows.extend(body.into_iter().take(body_visible));
            return rows;
        }
        let mut body: Vec<Line<'static>> = Vec::new();
        let selected = self.ai.cmd_selected.min(hits.len() - 1);
        let mut sel_row = body.len();
        for (i, spec) in hits.iter().enumerate() {
            let style = if i == selected {
                selected_style
            } else {
                Style::default()
            };
            if i == selected {
                sel_row = body.len();
            }
            wrapped(&mut body, &format!(" {}", spec.path), style, width);
        }
        // Window the body around the selected row,
        // bounded by the rows the pinned feedback
        // leaves — the same windowing the switcher
        // dropdown applies to its full area.
        let total = body.len();
        let start = if total <= body_visible {
            0
        } else {
            sel_row
                .saturating_sub(body_visible - 1)
                .min(total.saturating_sub(body_visible))
        };
        rows.extend(body.into_iter().skip(start).take(body_visible));
        rows
    }
}

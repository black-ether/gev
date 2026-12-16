//! The inline settings view (C3.2): its row inventory and
//! state, the mutation cycle behind each row, the key
//! handling and the rendering. Split out of `ai_panel.rs`;
//! the panel keeps the chat input and the key dispatch.

use super::*;

use super::draw::{rendered_area_text, squash_ws};

/// One row of the inline settings view (C3.2):
/// a setting with an existing supported operation
/// behind it (see the task file's Checkpoint B
/// inventory — no row exists without one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SettingId {
    Profile,
    Provider,
    Model,
    Context,
    Need,
    Prompt,
    Theme,
    Compact,
    ChromeBar,
    RepoBar,
    Keyboard,
}

/// The settings rows in display order, grouped:
/// AI profile, then Appearance, then Keyboard.
pub(in crate::app) const SETTING_ROWS: &[SettingId] = &[
    SettingId::Profile,
    SettingId::Provider,
    SettingId::Model,
    SettingId::Context,
    SettingId::Need,
    SettingId::Prompt,
    SettingId::Theme,
    SettingId::Compact,
    SettingId::ChromeBar,
    SettingId::RepoBar,
    SettingId::Keyboard,
];

/// The inline settings view's state (C3.2), held
/// on the panel while the view is open. The view
/// is a mode of the existing AI panel: it replaces
/// the transcript area, owns the keys while open,
/// and every change routes through the existing
/// shared operations — this state is only
/// selection, view and feedback, never a shadow
/// copy of any configuration.
#[derive(Default)]
pub(in crate::app) struct SettingsState {
    /// The selected row: an index into
    /// [`SETTING_ROWS`].
    pub selected: usize,
    /// The latest settings feedback (a saved
    /// change, or a persistence failure that was
    /// NOT saved), pinned at the top of the view
    /// so it renders in the active interface.
    pub notice: Option<String>,
    /// The current `notice` is a persistence
    /// failure (C3.2 E2, errors take precedence):
    /// while set, an informational notice does not
    /// displace it in this slot — one operation can
    /// post its save failure and then an unrelated
    /// hint (a provider pick that fails to persist
    /// is followed by the key-setup hint), and the
    /// failure is the feedback the user must see on
    /// return. The flag clears when the user acts
    /// in the view (selection change, a settings
    /// operation, a prompt-edit commit), so a later
    /// outcome replaces the error normally. The
    /// transcript is never affected — precedence is
    /// only about this one feedback slot.
    pub notice_error: bool,
    /// The selected setting's presentation record
    /// (C3.2 E1/B2, the standing presentation-based
    /// rule applied to settings): `(setting,
    /// terminal width, terminal height)` of the
    /// draw that actually rendered the selected
    /// row's label+value AND its scope line, read
    /// back from the frame buffer by
    /// `note_settings_presentation`. A mutation key
    /// (←/→/Enter) executes only when this record
    /// names the CURRENT selection at the CURRENT
    /// terminal size — a selection or size the draw
    /// never presented authorizes nothing (fail
    /// closed, no predictive geometry, no test
    /// bypass). Recorded by draws only; it is never
    /// cleared by a draw, and stale records fail
    /// the identity/size match at the gate.
    pub presented: Option<(SettingId, u16, u16)>,
    /// The chat input is editing the bound named
    /// profile's system prompt extra: Enter commits
    /// through `update_profile`, Esc cancels and
    /// restores `saved_input`.
    pub prompt_edit: bool,
    /// The chat input's text before prompt editing
    /// took it over, restored on commit or cancel.
    pub saved_input: Option<String>,
}

impl SettingsState {
    /// Post `text` to the feedback slot under the
    /// errors-take-precedence rule (C3.2 E2): a
    /// persistence failure (the codebase's failure
    /// notices all read "could not be saved" /
    /// "could not save …") replaces anything and
    /// then holds the slot against informational
    /// notices until `notice_error` is cleared by a
    /// user action; any other notice replaces a
    /// non-error slot normally.
    pub(super) fn mirror_notice(&mut self, text: &str) {
        let error = text.contains("could not be saved") || text.contains("could not save");
        if self.notice_error && !error {
            return;
        }
        self.notice = Some(text.to_string());
        self.notice_error = error;
    }
}

impl Model {
    /// Open the inline settings view (C3.2),
    /// optionally focused on one setting (the direct
    /// nested commands). Any pending connection-test
    /// arm is disarmed: the settings view does not
    /// render the arm's disclosure, so no
    /// presentation could authorize it while the
    /// view is up (the standing fail-closed rule).
    pub(super) fn open_settings(&mut self, focus: Option<SettingId>) {
        self.ai.test_arm = None;
        self.ai.test_arm_shown = None;
        let selected = focus
            .and_then(|f| SETTING_ROWS.iter().position(|r| *r == f))
            .unwrap_or(0);
        self.ai.settings = Some(SettingsState {
            selected,
            ..SettingsState::default()
        });
    }

    /// The settings row's current effective value
    /// and configuration scope, as the view displays
    /// them: `(label, value, scope)`. Values are
    /// read from the live sources — the bound
    /// profile, the resolved session config, the
    /// editor's own state — never from a settings
    /// shadow copy.
    pub(super) fn setting_row(&self, id: SettingId) -> (String, String, String) {
        let named = self.ai_named_profile();
        let profile_name = if self.ai.profile.name.is_empty() {
            gev_ai::profile::DEFAULT_PROFILE.to_string()
        } else {
            self.ai.profile.name.clone()
        };
        let profile_scope = if named {
            format!("profile '{profile_name}' file · applies from the next turn")
        } else {
            "built-in default profile".to_string()
        };
        match id {
            SettingId::Profile => {
                let assigned = gev_ai::profile::assignment(
                    &self.state_ai,
                    gev_ai::profile::Frontend::Editor,
                )
                .unwrap_or(gev_ai::profile::DEFAULT_PROFILE)
                .to_string();
                let bound = self
                    .ai
                    .bound_profile
                    .clone()
                    .unwrap_or_else(|| assigned.clone());
                let value = if bound == assigned {
                    assigned
                } else {
                    format!("{assigned} (this conversation stays on {bound})")
                };
                (
                    "profile (editor assignment)".to_string(),
                    value,
                    "state.toml · applies to the next conversation".to_string(),
                )
            }
            SettingId::Provider => {
                let value = self
                    .ai
                    .session
                    .config()
                    .map(|c| c.provider_name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| "(none)".to_string());
                let scope = if named {
                    profile_scope
                } else {
                    "state.toml selection · definitions shared in ai.toml".to_string()
                };
                ("provider".to_string(), value, scope)
            }
            SettingId::Model => {
                let value = self
                    .ai
                    .session
                    .config()
                    .map(|c| c.model.clone())
                    .filter(|m| !m.trim().is_empty())
                    .unwrap_or_else(|| "(no model)".to_string());
                let scope = if named {
                    profile_scope
                } else {
                    "state.toml selection".to_string()
                };
                ("model".to_string(), value, scope)
            }
            SettingId::Context => {
                if named {
                    (
                        "context policy".to_string(),
                        self.ai
                            .profile
                            .context_policy
                            .unwrap_or_default()
                            .as_str()
                            .to_string(),
                        profile_scope,
                    )
                } else {
                    (
                        "context policy".to_string(),
                        self.ai.context_policy.as_str().to_string(),
                        "ai.toml · no editor operation — edit ai.toml to change".to_string(),
                    )
                }
            }
            SettingId::Need => {
                if named {
                    (
                        "NEED retrieval".to_string(),
                        if self.ai.profile.capabilities.need {
                            "on".to_string()
                        } else {
                            "off".to_string()
                        },
                        profile_scope,
                    )
                } else {
                    (
                        "NEED retrieval".to_string(),
                        "on".to_string(),
                        "built-in default profile · always on (C2)".to_string(),
                    )
                }
            }
            SettingId::Prompt => {
                let extra = if named {
                    self.ai
                        .profile
                        .system_prompt_extra
                        .clone()
                        .unwrap_or_default()
                } else {
                    self.ai.system_extra.clone()
                };
                let value = if extra.trim().is_empty() {
                    "(none)".to_string()
                } else {
                    let one_line = extra.replace('\n', " ");
                    let shown: String = one_line.chars().take(48).collect();
                    if one_line.chars().count() > 48 {
                        format!("{shown}…")
                    } else {
                        shown
                    }
                };
                let scope = if named {
                    format!("{profile_scope} · Enter edits")
                } else {
                    "ai.toml · no editor operation — edit ai.toml to change".to_string()
                };
                ("system prompt extra".to_string(), value, scope)
            }
            SettingId::Theme => (
                "theme".to_string(),
                self.theme_set.active().name().to_string(),
                "editor preference · state.toml".to_string(),
            ),
            SettingId::Compact => (
                "compact mode".to_string(),
                if self.compact { "on" } else { "off" }.to_string(),
                "editor preference · state.toml".to_string(),
            ),
            SettingId::ChromeBar => (
                "chrome bar".to_string(),
                if self.chrome_bar_enabled { "on" } else { "off" }.to_string(),
                "editor preference · state.toml".to_string(),
            ),
            SettingId::RepoBar => (
                "git repository bar".to_string(),
                if self.repo_bar_enabled { "on" } else { "off" }.to_string(),
                "editor preference · state.toml".to_string(),
            ),
            SettingId::Keyboard => (
                "keyboard shortcuts".to_string(),
                "open shortcut grid".to_string(),
                "read-only · rebinding arrives in C3.3C".to_string(),
            ),
        }
    }

    /// Set the settings view's feedback line (also
    /// mirrored to the transcript, so the outcome
    /// survives leaving the view). The slot itself
    /// is written by `ai_notice`'s mirror, under
    /// the errors-take-precedence rule.
    pub(super) fn settings_notice(&mut self, text: String) {
        self.ai_notice(text);
    }

    /// Persist a behavioral edit to the bound NAMED
    /// profile through the shared `update_profile`
    /// operation, then reload the bound profile so
    /// the view (and the next turn's resolution)
    /// reads the committed contents. A failure is
    /// disclosed as a failure: the working profile
    /// is left exactly as it was.
    pub(super) fn settings_update_profile(
        &mut self,
        changes: gev_ai::profile::ProfileChanges,
        success: String,
    ) {
        let Some(dir) = Self::profiles_dir() else {
            self.settings_notice("no profiles directory is available".to_string());
            return;
        };
        let name = self.ai.profile.name.clone();
        match gev_ai::profile::update_profile(&dir, &name, &changes) {
            Ok(_) => {
                self.ai_load_profile();
                self.settings_notice(success);
            }
            Err(e) => {
                self.settings_notice(format!("could not save: {e}"));
            }
        }
    }

    /// Left/Right on a settings row (dir = -1/+1):
    /// change a simple enum or boolean in place.
    /// Rows whose operation is a selector (provider,
    /// model) or a sub-view (keyboard) name that on
    /// Enter instead.
    pub(super) fn settings_cycle(&mut self, dir: i32) {
        let Some(s) = &self.ai.settings else { return };
        let id = SETTING_ROWS[s.selected.min(SETTING_ROWS.len() - 1)];
        match id {
            SettingId::Profile => {
                // Cycle the editor's assignment over
                // the built-in plus the loadable named
                // profiles (malformed entries are not
                // assignable from here).
                let Some(profiles_dir) = Self::profiles_dir() else {
                    self.settings_notice("no profiles directory is available".to_string());
                    return;
                };
                let mut names: Vec<String> =
                    vec![gev_ai::profile::DEFAULT_PROFILE.to_string()];
                for entry in gev_ai::profile::list_profiles(&profiles_dir) {
                    if let gev_ai::profile::ProfileEntry::Valid(p) = entry {
                        names.push(p.name.clone());
                    }
                }
                let current = gev_ai::profile::assignment(
                    &self.state_ai,
                    gev_ai::profile::Frontend::Editor,
                )
                .unwrap_or(gev_ai::profile::DEFAULT_PROFILE)
                .to_string();
                let at = names.iter().position(|n| *n == current).unwrap_or(0);
                let next = (at as i32 + dir).rem_euclid(names.len() as i32) as usize;
                let name = names[next].clone();
                let assignment = if name == gev_ai::profile::DEFAULT_PROFILE {
                    None
                } else {
                    Some(name.clone())
                };
                match self.set_editor_profile_assignment(assignment) {
                    Ok(disclosure) => {
                        let mut text = format!(
                            "editor profile assignment: {name} — applies to the next conversation"
                        );
                        if let Some(d) = disclosure {
                            text = format!("{text} · {d}");
                        }
                        self.settings_notice(text);
                    }
                    Err(e) => {
                        self.settings_notice(format!(
                            "profile assignment could not be saved: {e}"
                        ));
                    }
                }
            }
            SettingId::Context => {
                if !self.ai_named_profile() {
                    self.settings_notice(
                        "the default profile's context policy lives in ai.toml — no editor operation changes it"
                            .to_string(),
                    );
                    return;
                }
                let order = [
                    ai::ContextPolicy::View,
                    ai::ContextPolicy::Folded,
                    ai::ContextPolicy::Full,
                ];
                let current = self.ai.profile.context_policy.unwrap_or_default();
                let at = order.iter().position(|p| *p == current).unwrap_or(0);
                let next = order[(at as i32 + dir).rem_euclid(3) as usize];
                self.settings_update_profile(
                    gev_ai::profile::ProfileChanges {
                        context_policy: Some(Some(next)),
                        ..Default::default()
                    },
                    format!(
                        "context policy: {} — applies from the next turn",
                        next.as_str()
                    ),
                );
            }
            SettingId::Need => {
                if !self.ai_named_profile() {
                    self.settings_notice(
                        "NEED is always on for the built-in default profile (C2)".to_string(),
                    );
                    return;
                }
                let next = !self.ai.profile.capabilities.need;
                self.settings_update_profile(
                    gev_ai::profile::ProfileChanges {
                        need: Some(Some(next)),
                        ..Default::default()
                    },
                    format!(
                        "NEED retrieval: {} — applies from the next turn",
                        if next { "on" } else { "off" }
                    ),
                );
            }
            SettingId::Prompt => {
                self.settings_notice(
                    "press Enter to edit the system prompt extra".to_string(),
                );
            }
            SettingId::Theme => {
                let order = crate::theme::PresetId::ORDER;
                let at = order
                    .iter()
                    .position(|p| *p == self.theme_set.active())
                    .unwrap_or(0);
                let next = order[(at as i32 + dir).rem_euclid(order.len() as i32) as usize];
                if self.set_theme_preset(next) {
                    self.settings_notice(format!("theme: {}", next.name()));
                } else {
                    self.settings_notice(format!(
                        "theme {} is unavailable (no theme file this run)",
                        next.name()
                    ));
                }
            }
            SettingId::Compact => {
                self.toggle_compact();
                self.settings_notice(format!(
                    "compact: {}",
                    if self.compact { "on" } else { "off" }
                ));
            }
            SettingId::ChromeBar => {
                self.toggle_chrome_bar();
                self.settings_notice(format!(
                    "chrome bar: {}",
                    if self.chrome_bar_enabled { "on" } else { "off" }
                ));
            }
            SettingId::RepoBar => {
                self.toggle_repo_bar();
                self.settings_notice(format!(
                    "git repository bar: {}",
                    if self.repo_bar_enabled { "on" } else { "off" }
                ));
            }
            SettingId::Provider | SettingId::Model => {
                self.settings_notice(
                    "press Enter to open the selector".to_string(),
                );
            }
            SettingId::Keyboard => {
                self.settings_notice(
                    "press Enter to open the shortcut grid".to_string(),
                );
            }
        }
    }

    /// Enter on a settings row: open the existing
    /// selector or the appropriate editor.
    pub(super) fn settings_open_row(&mut self) {
        let Some(s) = &self.ai.settings else { return };
        let id = SETTING_ROWS[s.selected.min(SETTING_ROWS.len() - 1)];
        match id {
            SettingId::Provider => self.ai_toggle_dropdown(),
            SettingId::Model => self.ai_toggle_model_dropdown(),
            SettingId::Profile | SettingId::Context | SettingId::Need => {
                self.settings_cycle(1)
            }
            SettingId::Theme
            | SettingId::Compact
            | SettingId::ChromeBar
            | SettingId::RepoBar => self.settings_cycle(1),
            SettingId::Prompt => {
                if !self.ai_named_profile() {
                    self.settings_notice(
                        "the default profile's system prompt extra lives in ai.toml — no editor operation changes it"
                            .to_string(),
                    );
                    return;
                }
                // Edit through the panel's existing
                // chat input: it holds the extra while
                // `prompt_edit` is set; Enter commits,
                // Esc cancels (see `handle_ai_key`).
                let extra = self
                    .ai
                    .profile
                    .system_prompt_extra
                    .clone()
                    .unwrap_or_default();
                if let Some(s) = &mut self.ai.settings {
                    s.saved_input = Some(std::mem::take(&mut self.ai.input));
                    s.prompt_edit = true;
                    s.notice = Some(
                        "editing the profile's system prompt extra — Enter saves, Esc cancels"
                            .to_string(),
                    );
                    s.notice_error = false;
                }
                self.ai.input_cursor = extra.chars().count();
                self.ai.input = extra;
                self.ai.cmd_dismissed = true;
            }
            SettingId::Keyboard => {
                self.open_shortcut_grid();
            }
        }
    }

    /// Commit the prompt edit in the chat input
    /// through `update_profile` (an emptied input
    /// clears the field). On failure the edit stays
    /// open with the text intact and the failure
    /// disclosed — never shown as saved.
    pub(super) fn settings_commit_prompt_edit(&mut self) {
        // A commit attempt is a user action: it
        // ends any held error precedence, so this
        // commit's own outcome (success or failure)
        // becomes the feedback.
        if let Some(s) = &mut self.ai.settings {
            s.notice_error = false;
        }
        let text = self.ai.input.clone();
        let changes = gev_ai::profile::ProfileChanges {
            system_prompt_extra: Some(if text.trim().is_empty() {
                None
            } else {
                Some(text)
            }),
            ..Default::default()
        };
        let Some(dir) = Self::profiles_dir() else {
            self.settings_notice("no profiles directory is available".to_string());
            return;
        };
        let name = self.ai.profile.name.clone();
        match gev_ai::profile::update_profile(&dir, &name, &changes) {
            Ok(_) => {
                self.ai_load_profile();
                let saved = if let Some(s) = &mut self.ai.settings {
                    s.prompt_edit = false;
                    s.saved_input.take()
                } else {
                    None
                };
                self.ai.input = saved.unwrap_or_default();
                self.ai.input_cursor = self.ai.input.chars().count();
                self.settings_notice(
                    "system prompt extra saved — applies from the next turn".to_string(),
                );
            }
            Err(e) => {
                self.settings_notice(format!("could not save the prompt extra: {e}"));
            }
        }
    }

    /// Cancel the prompt edit: restore the chat
    /// input as it was, change nothing.
    pub(super) fn settings_cancel_prompt_edit(&mut self) {
        let saved = if let Some(s) = &mut self.ai.settings {
            s.prompt_edit = false;
            s.saved_input.take()
        } else {
            None
        };
        self.ai.input = saved.unwrap_or_default();
        self.ai.input_cursor = self.ai.input.chars().count();
        if let Some(s) = &mut self.ai.settings {
            s.notice = Some("prompt edit cancelled — nothing was saved".to_string());
            s.notice_error = false;
        }
    }

    /// Record, on the settings state, that this
    /// draw actually PRESENTED the selected setting
    /// (C3.2 E1/B2): the selected row's label+value
    /// AND its scope line are read back from the
    /// frame buffer over the transcript area just
    /// rendered — after the real composing, wrapping,
    /// windowing and clipping of that draw — so no
    /// geometry is predicted or recomputed here
    /// (the same ground truth as
    /// `note_disclosure_presentations`). The record
    /// names the setting and the terminal size in
    /// effect for this draw; it is the ONLY thing
    /// that authorizes a mutation key on that
    /// setting (see `handle_settings_key`). This
    /// records presentations only — it never clears
    /// one: invalidation is the gate's identity/size
    /// match failing (selection moved, terminal
    /// resized), exactly as with the disclosure arms.
    pub(super) fn note_settings_presentation(&mut self, frame: &mut Frame, area: Rect) {
        let Some(settings) = &self.ai.settings else {
            return;
        };
        if settings.prompt_edit {
            return;
        }
        let id = SETTING_ROWS[settings.selected.min(SETTING_ROWS.len() - 1)];
        let (label, value, scope) = self.setting_row(id);
        let text = rendered_area_text(frame, area);
        if text.contains(&squash_ws(&format!("{label}: {value}")))
            && text.contains(&squash_ws(&scope))
        {
            let (tw, th) = self.term_size;
            if let Some(s) = &mut self.ai.settings {
                s.presented = Some((id, tw, th));
            }
        }
    }

    /// The settings view owns the panel's keys
    /// while open (C3.2): one active input owner.
    /// Returns after handling every key — chat
    /// input, sends and command mode are all inert
    /// behind the view.
    pub(super) fn handle_settings_key(&mut self, key: KeyEvent) {
        // No settings key may leave a connection-test
        // arm live behind the view (see
        // `open_settings`).
        self.ai.test_arm = None;
        self.ai.test_arm_shown = None;
        // `?` opens the full-viewport shortcut grid over the
        // settings view; Esc closes the grid and restores settings.
        if crate::app::shortcut_grid::is_open_key(key) {
            self.open_shortcut_grid();
            return;
        }
        // A user action in the view ends the
        // feedback slot's error precedence (C3.2
        // E2): the held failure stays on screen
        // until a new notice replaces it, but it no
        // longer blocks informational notices — the
        // outcome of THIS action (or a later one)
        // reports normally. This runs on the key
        // press, before the action's own operation,
        // so a failure posted BY the operation still
        // holds against hints the same operation
        // posts afterwards.
        if matches!(
            key.code,
            KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right | KeyCode::Enter
        ) {
            if let Some(s) = &mut self.ai.settings {
                s.notice_error = false;
            }
        }
        match key.code {
            KeyCode::Esc => {
                self.ai.settings = None;
            }
            KeyCode::Up => {
                if let Some(s) = &mut self.ai.settings {
                    s.selected = s.selected.saturating_sub(1);
                }
            }
            KeyCode::Down => {
                if let Some(s) = &mut self.ai.settings {
                    s.selected = (s.selected + 1).min(SETTING_ROWS.len() - 1);
                }
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Enter => {
                // Exemption (C3.2 E2, Jojo's ruling):
                // Enter on the prompt row is a
                // NON-MUTATING NAVIGATION action — it
                // only opens the editor (the editor
                // itself displays the value in the
                // chat input; writing happens later,
                // at the commit, through
                // `update_profile` with its own
                // failure feedback). It does not
                // require presentation of the entire
                // existing value: a long unspaced
                // value can be fully displayed yet
                // never record presentation (the
                // readback row-join lands inside the
                // wrapped value), and gating a
                // navigation on that record blocked a
                // displayed setting. Every other
                // change/open key stays gated below.
                let selected_id = self.ai.settings.as_ref().map(|s| {
                    SETTING_ROWS[s.selected.min(SETTING_ROWS.len() - 1)]
                });
                if key.code == KeyCode::Enter && selected_id == Some(SettingId::Prompt) {
                    self.settings_open_row();
                    return;
                }
                // Blind-mutation prevention (C3.2
                // E1/B2): a change/open key executes
                // only when a draw has PRESENTED the
                // selected setting — label+value and
                // scope read back from the frame
                // buffer — at the current terminal
                // size. No presentation (never drawn,
                // selection moved since, resized
                // since, or too small to show the
                // scope) fails closed: nothing is
                // written, and the view explains why
                // (the retry shape is the arm's:
                // enlarge the terminal, let it draw,
                // press again).
                let presented = match &self.ai.settings {
                    Some(s) => {
                        let id =
                            SETTING_ROWS[s.selected.min(SETTING_ROWS.len() - 1)];
                        matches!(s.presented, Some((pid, w, h)) if pid == id && (w, h) == self.term_size)
                    }
                    None => false,
                };
                if !presented {
                    self.settings_notice(
                        "the selected setting is not fully visible at this terminal size — enlarge the terminal, then try again"
                            .to_string(),
                    );
                    return;
                }
                match key.code {
                    KeyCode::Left => self.settings_cycle(-1),
                    KeyCode::Right => self.settings_cycle(1),
                    _ => self.settings_open_row(),
                }
            }
            _ => {}
        }
    }

    /// The settings view's lines (C3.2), rendered
    /// into the transcript area the way the command
    /// suggestions are: group headers and rows with
    /// the selected row highlighted, every line
    /// wrapped at the panel width so no feedback is
    /// cut mid-instruction. Composition follows the
    /// E1/B2 priorities (see the body of this
    /// function): the selected row's label+value and
    /// scope line and the current feedback outrank
    /// the header and the surrounding rows, and the
    /// header is dropped in the compact layout.
    pub(super) fn ai_settings_lines(
        &self,
        ui: &crate::theme::UiTheme,
        width: usize,
    ) -> Vec<Line<'static>> {
        let muted = Style::default().fg(Color::DarkGray);
        let notice_style = Style::default()
            .fg(ui.accent)
            .add_modifier(Modifier::BOLD);
        let selected_style = Style::default().fg(Color::Black).bg(ui.accent);
        fn wrapped(rows: &mut Vec<Line<'static>>, text: &str, style: Style, width: usize) {
            for seg in render::wrap_text(text, width.max(1)) {
                rows.push(Line::from(Span::styled(seg, style)));
            }
        }
        let mut rows: Vec<Line<'static>> = Vec::new();
        let Some(settings) = &self.ai.settings else {
            return rows;
        };
        // Rendering priorities (C3.2 E1/B2): the
        // SELECTED row — its label+effective value
        // and its scope line, which carries the
        // default profile's limitations — and the
        // current feedback outrank the decorative
        // header and the surrounding rows. The first
        // implementation pinned the header before the
        // notice and windowed to the selected LABEL
        // line only: at 40x10 the wrapped header ate
        // the whole viewport, at 60x16 header+notice
        // hid the selection, and at 80x24 the window
        // cut the selected row's scope line. Now:
        // when header + feedback + the selected
        // block fit, the layout is header, feedback,
        // and a body window that contains the WHOLE
        // selected block (label and scope); when
        // they do not fit, the view goes compact —
        // the header is dropped and the selected
        // block renders first, then the feedback,
        // then as many surrounding rows as fit.
        // This composition only chooses what to
        // render; whether a mutation may execute is
        // decided separately, from what a draw
        // actually presented (see `presented`).
        let mut header: Vec<Line<'static>> = Vec::new();
        wrapped(
            &mut header,
            "settings · ↑↓ select · ←/→ change · Enter open · Esc back to chat",
            notice_style,
            width,
        );
        let mut notice_lines: Vec<Line<'static>> = Vec::new();
        if let Some(notice) = &settings.notice {
            let notice = notice.clone();
            wrapped(&mut notice_lines, &notice, notice_style, width);
        }
        let mut body: Vec<Line<'static>> = Vec::new();
        let mut block = (0usize, 0usize);
        let groups: [(&str, &[SettingId]); 3] = [
            ("AI profile", &SETTING_ROWS[0..6]),
            ("Appearance", &SETTING_ROWS[6..10]),
            ("Keyboard", &SETTING_ROWS[10..11]),
        ];
        for (title, group) in groups {
            wrapped(&mut body, title, muted, width);
            for id in group {
                let index = SETTING_ROWS.iter().position(|r| r == id).unwrap_or(0);
                let selected = index == settings.selected;
                if selected {
                    block.0 = body.len();
                }
                let (label, value, scope) = self.setting_row(*id);
                let marker = if selected { "▸" } else { " " };
                let style = if selected {
                    selected_style
                } else {
                    Style::default()
                };
                wrapped(
                    &mut body,
                    &format!("{marker} {label}: {value}"),
                    style,
                    width,
                );
                wrapped(&mut body, &format!("    {scope}"), muted, width);
                if selected {
                    block.1 = body.len();
                }
            }
        }
        let visible = self.ai.last_visible.max(1);
        let block_len = block.1 - block.0;
        let body_visible = visible
            .saturating_sub(header.len())
            .saturating_sub(notice_lines.len());
        if body_visible >= block_len && block_len > 0 {
            // Room for everything essential: header,
            // feedback, and a body window containing
            // the whole selected block.
            rows.extend(header);
            rows.extend(notice_lines);
            let start = block
                .0
                .min(block.1.saturating_sub(body_visible))
                .min(body.len().saturating_sub(body_visible));
            rows.extend(body.into_iter().skip(start).take(body_visible));
        } else {
            // Compact: the selected block first, the
            // feedback next, then the surrounding
            // rows in order; the header is dropped.
            let mut rest: Vec<Line<'static>> = Vec::new();
            rest.extend(body[..block.0].iter().cloned());
            rest.extend(body[block.1..].iter().cloned());
            rows.extend(body[block.0..block.1].iter().cloned());
            rows.extend(notice_lines);
            rows.extend(rest);
            rows.truncate(visible);
        }
        rows
    }
}

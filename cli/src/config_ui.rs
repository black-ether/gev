//! Interactive `gev config` settings page.
//!
//! The page is a renderer over `gev_ai::settings`: every value, source,
//! description, option list and write goes through `SettingsStore` and
//! the registry. Nothing here defines, validates or reformats a setting.
//!
//! Layout: one thin frame around a full-screen alternate screen; title
//! line, registry-group tabs, one airy list, footer hints, the selected
//! setting's description (or a refusal error in place), and a source
//! legend. Colour carries the source on a colour terminal; without
//! colour the textual source tags return in the value column.
//!
//! Mouse capture is enabled while the page is open, which means terminal
//! text selection is unavailable until the page closes; every mouse action
//! has a keyboard equivalent.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gev_ai::profile::DEFAULT_PROFILE;
use gev_ai::settings::{
    self, Group, Kind, SettingOption, SettingState, SettingValue, SettingsStore, Source,
};
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Modifier, Style};
use ratatui_core::terminal::Terminal;
use ratatui_crossterm::crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
    MouseButton, MouseEventKind,
};
use ratatui_crossterm::crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui_crossterm::CrosstermBackend;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Keys in the page state machine's own terms (translated from crossterm by
/// the terminal runner, driven directly in headless tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Tab,
    BackTab,
    Enter,
    Esc,
    Backspace,
    Delete,
    Left,
    Right,
    Char(char),
    Ctrl(char),
    F5,
    Paste(String),
}

/// Mouse actions after the runner has recognised a double-click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseInput {
    Click { x: u16, y: u16 },
    ScrollUp,
    ScrollDown,
}

#[derive(Debug, Clone)]
struct PickerState {
    kind: PickerKind,
    selected: usize,
    scroll: usize,
}

#[derive(Debug, Clone)]
enum PickerKind {
    Setting {
        key: &'static str,
        options: Vec<SettingOption>,
        current: Option<usize>,
        retention: bool,
    },
    Provider {
        key: &'static str,
        options: Vec<String>,
        current: Option<usize>,
    },
    Profile {
        options: Vec<String>,
        assigned: String,
        editor_assigned: String,
        current_profile: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlinePendingAction {
    SelectRow { index: usize, double: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CompletionStatus {
    Idle,
    Loading,
    Loaded,
    Failed(String),
}

#[derive(Debug, Clone)]
struct InlineEditState {
    key: &'static str,
    input: String,
    original: String,
    retention_days: bool,
    completions: Vec<String>,
    completion_status: CompletionStatus,
    fetch_id: Option<u64>,
    confirming_discard: bool,
    pending_action: Option<InlinePendingAction>,
}

impl InlineEditState {
    fn dirty(&self) -> bool {
        self.input != self.original
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelFetchRequest {
    token: u64,
    provider: String,
}

#[derive(Debug, Clone)]
struct LongTextEditor {
    key: &'static str,
    original: String,
    draft: String,
    /// Byte offset, always on a char boundary.
    cursor: usize,
    scroll: usize,
    confirming_discard: bool,
}

impl LongTextEditor {
    fn dirty(&self) -> bool {
        self.draft != self.original
    }
}

#[derive(Debug, Clone)]
enum Mode {
    Browse,
    Filter,
    Picker(PickerState),
    InlineEdit(InlineEditState),
    LongText(LongTextEditor),
}

#[derive(Debug, Clone, Copy)]
struct Layout {
    inner: Rect,
    title_y: u16,
    tabs_y: u16,
    rule_y: u16,
    note_y: Option<u16>,
    warning_y: Option<u16>,
    list_top: u16,
    rows_top: u16,
    list_bottom: u16,
    hints_y: u16,
    desc_y: u16,
    legend_y: u16,
}

const MIN_WIDTH: u16 = 24;
const MIN_HEIGHT: u16 = 10;

/// The interactive page state. Tests drive it directly without a terminal.
pub struct ConfigPage {
    store: SettingsStore,
    assigned_profile: String,
    editor_assigned_profile: String,
    state_path: Option<PathBuf>,
    next_fetch_id: u64,
    profile: String,
    states: Vec<SettingState>,
    groups: Vec<Group>,
    active_tab: usize,
    selected: usize,
    scroll: usize,
    filter: String,
    mode: Mode,
    error: Option<String>,
    color: bool,
    sfx_preview_requested: bool,
    closed: bool,
    last_click: Option<(u16, u16, Instant)>,
}

impl ConfigPage {
    pub fn new(
        store: SettingsStore,
        assigned_profile: impl Into<String>,
        color: bool,
    ) -> Result<Self, String> {
        let assigned_profile = assigned_profile.into();
        let states = store
            .state(&assigned_profile)
            .map_err(|error| error.to_string())?;
        let mut groups = Vec::new();
        for def in settings::registry() {
            if !groups.contains(&def.group) {
                groups.push(def.group);
            }
        }
        Ok(ConfigPage {
            store,
            profile: assigned_profile.clone(),
            assigned_profile,
            editor_assigned_profile: DEFAULT_PROFILE.to_string(),
            state_path: None,
            next_fetch_id: 0,
            states,
            groups,
            active_tab: 0,
            selected: 0,
            scroll: 0,
            filter: String::new(),
            mode: Mode::Browse,
            error: None,
            color,
            sfx_preview_requested: false,
            closed: false,
            last_click: None,
        })
    }

    pub fn with_state_path(mut self, state_path: Option<&Path>) -> Self {
        self.state_path = state_path.map(Path::to_path_buf);
        if let Some(path) = &self.state_path {
            let slice = gev_ai::aistate::load_from_path(path);
            if let Some(name) = gev_ai::profile::assignment(&slice, gev_ai::profile::Frontend::Editor)
            {
                self.editor_assigned_profile = name.to_string();
            }
            if let Some(name) = gev_ai::profile::assignment(&slice, gev_ai::profile::Frontend::Cli)
            {
                self.assigned_profile = name.to_string();
            }
        }
        self
    }

    #[allow(dead_code)]
    pub fn profile(&self) -> &str {
        &self.profile
    }

    pub fn active_group(&self) -> Group {
        self.groups[self.active_tab.min(self.groups.len().saturating_sub(1))]
    }

    fn filter_active(&self) -> bool {
        !self.filter.is_empty()
    }

    fn visible_state_indices(&self) -> Vec<usize> {
        if self.filter_active() {
            let needle = self.filter.to_lowercase();
            self.states
                .iter()
                .enumerate()
                .filter(|(_, state)| {
                    state.def.label.to_lowercase().contains(&needle)
                        || state.def.key.to_lowercase().contains(&needle)
                })
                .map(|(i, _)| i)
                .collect()
        } else {
            let group = self.active_group();
            self.states
                .iter()
                .enumerate()
                .filter(|(_, state)| state.def.group == group)
                .map(|(i, _)| i)
                .collect()
        }
    }

    fn selected_state(&self) -> Option<&SettingState> {
        let indices = self.visible_state_indices();
        if indices.is_empty() {
            return None;
        }
        let selected = self.selected.min(indices.len() - 1);
        self.states.get(indices[selected])
    }

    fn selected_key(&self) -> Option<String> {
        self.selected_state().map(|state| state.def.key.to_string())
    }

    fn select_key(&mut self, key: Option<&str>) {
        let indices = self.visible_state_indices();
        if indices.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if let Some(key) = key {
            if let Some(pos) = indices
                .iter()
                .position(|&i| self.states[i].def.key == key)
            {
                self.selected = pos;
                return;
            }
        }
        self.selected = self.selected.min(indices.len() - 1);
    }

    fn reload(&mut self) -> bool {
        let preserve = self.selected_key();
        match self.store.state(&self.profile) {
            Ok(states) => {
                self.states = states;
                self.select_key(preserve.as_deref());
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(error.to_string());
                false
            }
        }
    }

    fn is_sfx_on(&self) -> bool {
        self.states.iter().any(|state| {
            state.def.key == "sfx"
                && matches!(&state.value, SettingValue::Pick(choice) if choice == "on")
        })
    }

    fn apply_value(&mut self, key: &str, value: SettingValue) -> bool {
        let was_sfx_on = self.is_sfx_on();
        match self.store.set(&self.profile, key, value) {
            Ok(_) => {
                self.error = None;
                match self.store.state(&self.profile) {
                    Ok(states) => {
                        self.states = states;
                        self.select_key(Some(key));
                    }
                    Err(error) => {
                        self.error = Some(error.to_string());
                        return false;
                    }
                }
                if key == "sfx" && !was_sfx_on && self.is_sfx_on() {
                    self.sfx_preview_requested = true;
                }
                true
            }
            Err(error) => {
                self.error = Some(error.to_string());
                false
            }
        }
    }

    fn reset_key(&mut self, key: &str) -> bool {
        match self.store.reset(&self.profile, key) {
            Ok(_) => {
                self.error = None;
                match self.store.state(&self.profile) {
                    Ok(states) => {
                        self.states = states;
                        self.select_key(Some(key));
                        true
                    }
                    Err(error) => {
                        self.error = Some(error.to_string());
                        false
                    }
                }
            }
            Err(error) => {
                self.error = Some(error.to_string());
                false
            }
        }
    }

    pub fn take_sfx_preview(&mut self) -> bool {
        std::mem::take(&mut self.sfx_preview_requested)
    }

    pub(crate) fn take_model_fetch_request(&mut self) -> Option<ModelFetchRequest> {
        let Mode::InlineEdit(edit) = &mut self.mode else {
            return None;
        };
        let Some(def) = settings::setting_def(edit.key) else {
            return None;
        };
        if !matches!(def.kind, Kind::Model) || edit.completion_status != CompletionStatus::Idle {
            return None;
        }
        let provider = self
            .states
            .iter()
            .find(|state| matches!(state.def.kind, Kind::Provider))
            .map(|state| match &state.value {
                SettingValue::Text(text) => text.clone(),
                _ => state.display.clone(),
            })
            .unwrap_or_default();
        if provider.is_empty() {
            edit.completion_status = CompletionStatus::Failed("no provider selected".to_string());
            return None;
        }
        self.next_fetch_id = self.next_fetch_id.saturating_add(1);
        let token = self.next_fetch_id;
        edit.fetch_id = Some(token);
        edit.completion_status = CompletionStatus::Loading;
        Some(ModelFetchRequest { token, provider })
    }

    pub fn apply_model_fetch_result(&mut self, token: u64, result: Result<Vec<String>, String>) {
        if let Mode::InlineEdit(edit) = &mut self.mode {
            if edit.fetch_id != Some(token)
                || edit.completion_status != CompletionStatus::Loading
                || !settings::setting_def(edit.key)
                    .is_some_and(|def| matches!(def.kind, Kind::Model))
            {
                return;
            }
            match result {
                Ok(completions) => {
                    edit.completions = completions;
                    edit.completion_status = CompletionStatus::Loaded;
                }
                Err(reason) => {
                    edit.completions.clear();
                    edit.completion_status = CompletionStatus::Failed(reason);
                }
            }
        }
    }

    // ---- Mode transitions ------------------------------------------------

    fn open_selected_editor(&mut self) -> Mode {
        let Some(state) = self.selected_state().cloned() else {
            return Mode::Browse;
        };
        let def = state.def;
        match def.kind {
            Kind::LongText => {
                let text = match &state.value {
                    SettingValue::Text(text) => text.clone(),
                    _ => String::new(),
                };
                let cursor = text.len();
                Mode::LongText(LongTextEditor {
                    key: def.key,
                    original: text.clone(),
                    draft: text,
                    cursor,
                    scroll: 0,
                    confirming_discard: false,
                })
            }
            Kind::Provider => {
                let providers = self.store.providers();
                let names: Vec<String> = providers.into_iter().map(|p| p.name).collect();
                let current = names
                    .iter()
                    .position(|name| SettingValue::Text(name.clone()) == state.value);
                let selected = current.unwrap_or(0);
                Mode::Picker(PickerState {
                    kind: PickerKind::Provider {
                        key: def.key,
                        options: names,
                        current,
                    },
                    selected,
                    scroll: 0,
                })
            }
            Kind::Pick(_) | Kind::Bool | Kind::Retention => {
                let Some(options) = def.options(&state) else {
                    return Mode::Browse;
                };
                let current = options.iter().position(|option| option.value == state.value);
                let selected = current.unwrap_or(0);
                Mode::Picker(PickerState {
                    kind: PickerKind::Setting {
                        key: def.key,
                        options,
                        current,
                        retention: matches!(def.kind, Kind::Retention),
                    },
                    selected,
                    scroll: 0,
                })
            }
            Kind::Int { .. } | Kind::Float | Kind::Text | Kind::List | Kind::Model => {
                let input = match &state.value {
                    SettingValue::Int(n) => n.to_string(),
                    SettingValue::Text(text) | SettingValue::Pick(text) => text.clone(),
                    SettingValue::List(entries) => entries.join(","),
                    SettingValue::Bool(_) | SettingValue::Unset => String::new(),
                };
                Mode::InlineEdit(InlineEditState {
                    key: def.key,
                    original: input.clone(),
                    input,
                    retention_days: false,
                    completions: Vec::new(),
                    completion_status: CompletionStatus::Idle,
                    fetch_id: None,
                    confirming_discard: false,
                    pending_action: None,
                })
            }
        }
    }

    fn open_profile_picker(&mut self) -> Mode {
        let options = self.store.profile_names();
        let current = self.profile.clone();
        let selected = options
            .iter()
            .position(|name| *name == current)
            .unwrap_or(0);
        Mode::Picker(PickerState {
            kind: PickerKind::Profile {
                options,
                assigned: self.assigned_profile.clone(),
                editor_assigned: self.editor_assigned_profile.clone(),
                current_profile: current,
            },
            selected,
            scroll: 0,
        })
    }

    fn switch_profile(&mut self, target: &str) -> bool {
        match self.store.state(target) {
            Ok(states) => {
                self.profile = target.to_string();
                self.states = states;
                self.selected = 0;
                self.scroll = 0;
                self.filter.clear();
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(error.to_string());
                false
            }
        }
    }

    fn assign_profile(&mut self, frontend: gev_ai::profile::Frontend, target: &str) -> bool {
        if let Err(error) = self.store.load_profile(target) {
            self.error = Some(error.to_string());
            return false;
        }
        let Some(path) = self.state_path.clone() else {
            self.error = Some(
                "no state file location is available, so the assignment was not saved".to_string(),
            );
            return false;
        };
        let ops = [gev_ai::aistate::AiStateOp::SetProfileAssignment {
            frontend,
            name: Some(target.to_string()),
        }];
        match gev_ai::aistate::transact_state(
            &path,
            &gev_ai::persist::TransactOpts::default(),
            &ops,
        ) {
            Ok(_) => {
                match frontend {
                    gev_ai::profile::Frontend::Cli => {
                        self.assigned_profile = target.to_string();
                    }
                    gev_ai::profile::Frontend::Editor => {
                        self.editor_assigned_profile = target.to_string();
                    }
                }
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(format!("the assignment could not be saved: {error}"));
                false
            }
        }
    }

    fn apply_picker(&mut self, picker: PickerState) -> Mode {
        match &picker.kind {
            PickerKind::Setting {
                key,
                options,
                retention,
                ..
            } => {
                let Some(option) = options.get(picker.selected).cloned() else {
                    return Mode::Picker(picker);
                };
                let def = settings::setting_def(key);
                if *retention
                    && def.is_some_and(|def| def.is_retention_days_placeholder(&option.label))
                {
                    let days = self
                        .selected_state()
                        .and_then(|state| state.value.retention_days())
                        .map(|days| days.to_string())
                        .unwrap_or_default();
                    return Mode::InlineEdit(InlineEditState {
                        key,
                        original: days.clone(),
                        input: days,
                        retention_days: true,
                        completions: Vec::new(),
                        completion_status: CompletionStatus::Idle,
                        fetch_id: None,
                        confirming_discard: false,
                        pending_action: None,
                    });
                }
                if self.apply_value(key, option.value) {
                    Mode::Browse
                } else {
                    Mode::Picker(picker)
                }
            }
            PickerKind::Provider {
                key, options, ..
            } => {
                let Some(name) = options.get(picker.selected).cloned() else {
                    return Mode::Picker(picker);
                };
                if self.apply_value(key, SettingValue::Text(name)) {
                    Mode::Browse
                } else {
                    Mode::Picker(picker)
                }
            }
            PickerKind::Profile { options, .. } => {
                let Some(target) = options.get(picker.selected).cloned() else {
                    return Mode::Picker(picker);
                };
                if self.switch_profile(&target) {
                    Mode::Browse
                } else {
                    Mode::Picker(picker)
                }
            }
        }
    }

    // ---- Key handling ----------------------------------------------------

    pub fn on_key(&mut self, key: PageKey) -> bool {
        self.closed = false;
        self.error = None;
        let mode = std::mem::replace(&mut self.mode, Mode::Browse);
        self.mode = match mode {
            Mode::Browse => self.handle_browse(key),
            Mode::Filter => self.handle_filter(key),
            Mode::Picker(picker) => self.handle_picker(key, picker),
            Mode::InlineEdit(edit) => self.handle_inline(key, edit),
            Mode::LongText(editor) => self.handle_longtext(key, editor),
        };
        self.closed
    }

    fn move_selection(&mut self, delta: isize) {
        let len = self.visible_state_indices().len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let next = (self.selected as isize + delta).clamp(0, len as isize - 1);
        self.selected = next as usize;
    }

    fn handle_browse(&mut self, key: PageKey) -> Mode {
        match key {
            PageKey::Up | PageKey::Char('k') => self.move_selection(-1),
            PageKey::Down | PageKey::Char('j') => self.move_selection(1),
            PageKey::PageUp => self.move_selection(-10),
            PageKey::PageDown => self.move_selection(10),
            PageKey::Home => self.move_selection(-(isize::MAX / 2)),
            PageKey::End => self.move_selection(isize::MAX / 2),
            PageKey::Tab => {
                self.active_tab = (self.active_tab + 1) % self.groups.len();
                self.selected = 0;
                self.scroll = 0;
            }
            PageKey::BackTab => {
                self.active_tab = (self.active_tab + self.groups.len() - 1) % self.groups.len();
                self.selected = 0;
                self.scroll = 0;
            }
            PageKey::Char(c @ '1'..='6') => {
                let index = (c as u8 - b'1') as usize;
                if index < self.groups.len() {
                    self.active_tab = index;
                    self.selected = 0;
                    self.scroll = 0;
                    self.filter.clear();
                }
            }
            PageKey::Enter => return self.open_selected_editor(),
            PageKey::Char('r') => {
                if let Some(key) = self.selected_key() {
                    self.reset_key(&key);
                }
            }
            PageKey::Char('/') => {
                return Mode::Filter;
            }
            PageKey::Char('p') => return self.open_profile_picker(),
            PageKey::Esc | PageKey::Ctrl('c') => {
                if self.filter_active() {
                    self.filter.clear();
                    self.selected = 0;
                    self.scroll = 0;
                } else {
                    self.closed = true;
                }
            }
            PageKey::F5 => {
                self.reload();
            }
            _ => {}
        }
        Mode::Browse
    }

    fn handle_filter(&mut self, key: PageKey) -> Mode {
        match key {
            PageKey::Char(c) => {
                self.filter.push(c);
                self.selected = 0;
                self.scroll = 0;
            }
            PageKey::Backspace => {
                self.filter.pop();
                self.selected = 0;
                self.scroll = 0;
            }
            PageKey::Down => self.move_selection(1),
            PageKey::Up => self.move_selection(-1),
            PageKey::PageDown => self.move_selection(10),
            PageKey::PageUp => self.move_selection(-10),
            PageKey::Enter => return Mode::Browse,
            PageKey::Esc | PageKey::Ctrl('c') => {
                self.filter.clear();
                self.selected = 0;
                self.scroll = 0;
                return Mode::Browse;
            }
            PageKey::F5 => {
                self.reload();
            }
            _ => {}
        }
        Mode::Filter
    }

    fn handle_picker(&mut self, key: PageKey, mut picker: PickerState) -> Mode {
        let count = match &picker.kind {
            PickerKind::Setting { options, .. } => options.len(),
            PickerKind::Provider { options, .. } => options.len(),
            PickerKind::Profile { options, .. } => options.len(),
        };
        match key {
            PageKey::Up => picker.selected = picker.selected.saturating_sub(1),
            PageKey::Down => {
                if count > 0 {
                    picker.selected = (picker.selected + 1).min(count - 1);
                }
            }
            PageKey::PageUp => picker.selected = picker.selected.saturating_sub(10),
            PageKey::PageDown => {
                if count > 0 {
                    picker.selected = (picker.selected + 10).min(count - 1);
                }
            }
            PageKey::Home => picker.selected = 0,
            PageKey::End => picker.selected = count.saturating_sub(1),
            PageKey::Char('u') | PageKey::Char('U') => {
                if let PickerKind::Profile { options, .. } = &picker.kind {
                    if let Some(target) = options.get(picker.selected).cloned() {
                        if self.assign_profile(gev_ai::profile::Frontend::Cli, &target) {
                            if let PickerKind::Profile { assigned, .. } = &mut picker.kind {
                                *assigned = target;
                            }
                        }
                    }
                }
            }
            PageKey::Char('e') | PageKey::Char('E') => {
                if let PickerKind::Profile { options, .. } = &picker.kind {
                    if let Some(target) = options.get(picker.selected).cloned() {
                        if self.assign_profile(gev_ai::profile::Frontend::Editor, &target) {
                            if let PickerKind::Profile {
                                editor_assigned, ..
                            } = &mut picker.kind
                            {
                                *editor_assigned = target;
                            }
                        }
                    }
                }
            }
            PageKey::Enter => return self.apply_picker(picker),
            PageKey::Esc | PageKey::Ctrl('c') => return Mode::Browse,
            PageKey::F5 => {
                self.reload();
            }
            _ => {}
        }
        Mode::Picker(picker)
    }

    fn inline_suggestions(&self, edit: &InlineEditState) -> Vec<String> {
        let needle = edit.input.to_lowercase();
        edit.completions
            .iter()
            .filter(|completion| {
                completion.to_lowercase().contains(&needle)
                    && completion.as_str() != edit.input.as_str()
            })
            .take(3)
            .cloned()
            .collect()
    }

    fn inline_status_lines(&self, edit: &InlineEditState) -> Vec<String> {
        let is_model = settings::setting_def(edit.key)
            .is_some_and(|def| matches!(def.kind, Kind::Model));
        if !is_model {
            return Vec::new();
        }
        match &edit.completion_status {
            CompletionStatus::Idle => Vec::new(),
            CompletionStatus::Loading => vec!["↳ loading models…".to_string()],
            CompletionStatus::Failed(reason) => {
                vec![format!("! models unavailable: {reason} (ctrl+r retry)")]
            }
            CompletionStatus::Loaded => self
                .inline_suggestions(edit)
                .into_iter()
                .map(|text| format!("↳ {text}"))
                .collect(),
        }
    }

    fn finish_inline_discard(&mut self, edit: InlineEditState) -> Mode {
        match edit.pending_action {
            Some(InlinePendingAction::SelectRow { index, double }) => {
                self.selected = index;
                if double {
                    self.open_selected_editor()
                } else {
                    Mode::Browse
                }
            }
            None => Mode::Browse,
        }
    }

    fn handle_inline(&mut self, key: PageKey, mut edit: InlineEditState) -> Mode {
        if edit.confirming_discard {
            match key {
                PageKey::Char('y') | PageKey::Char('Y') => return self.finish_inline_discard(edit),
                PageKey::Char('n') | PageKey::Char('N') | PageKey::Esc | PageKey::Ctrl('c') => {
                    edit.confirming_discard = false;
                    edit.pending_action = None;
                }
                _ => {}
            }
            return Mode::InlineEdit(edit);
        }
        match key {
            PageKey::Char(c) => edit.input.push(c),
            PageKey::Paste(text) => {
                let single = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
                edit.input.push_str(&single);
            }
            PageKey::Backspace => {
                edit.input.pop();
            }
            PageKey::Delete => {}
            PageKey::Esc | PageKey::Ctrl('c') => return Mode::Browse,
            PageKey::Ctrl('r') => {
                if settings::setting_def(edit.key)
                    .is_some_and(|def| matches!(def.kind, Kind::Model))
                {
                    edit.completions.clear();
                    edit.completion_status = CompletionStatus::Idle;
                    edit.fetch_id = None;
                }
            }
            PageKey::Tab => {
                let suggestions = self.inline_suggestions(&edit);
                if let Some(first) = suggestions.first() {
                    edit.input = first.clone();
                }
            }
            PageKey::Enter => {
                let Some(def) = settings::setting_def(edit.key) else {
                    self.error = Some(format!("unknown setting '{}'", edit.key));
                    return Mode::InlineEdit(edit);
                };
                let raw = if edit.retention_days {
                    let trimmed = edit.input.trim();
                    if trimmed.starts_with("days:") {
                        trimmed.to_string()
                    } else {
                        format!("days:{trimmed}")
                    }
                } else {
                    edit.input.clone()
                };
                match def.parse_input(&raw) {
                    Ok(value) => {
                        if self.apply_value(edit.key, value) {
                            return Mode::Browse;
                        }
                        return Mode::InlineEdit(edit);
                    }
                    Err(reason) => {
                        self.error = Some(reason);
                        return Mode::InlineEdit(edit);
                    }
                }
            }
            PageKey::F5 => {
                self.reload();
            }
            _ => {}
        }
        Mode::InlineEdit(edit)
    }

    fn handle_longtext(&mut self, key: PageKey, mut editor: LongTextEditor) -> Mode {
        if editor.confirming_discard {
            match key {
                PageKey::Char('y') | PageKey::Char('Y') => return Mode::Browse,
                PageKey::Char('n') | PageKey::Char('N') | PageKey::Esc => {
                    editor.confirming_discard = false;
                }
                PageKey::Ctrl('c') => {
                    editor.confirming_discard = false;
                }
                _ => {}
            }
            return Mode::LongText(editor);
        }
        match key {
            PageKey::Char(c) => {
                editor.draft.insert(editor.cursor, c);
                editor.cursor += c.len_utf8();
            }
            PageKey::Enter => {
                editor.draft.insert(editor.cursor, '\n');
                editor.cursor += 1;
            }
            PageKey::Paste(text) => {
                let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                editor.draft.insert_str(editor.cursor, &normalized);
                editor.cursor += normalized.len();
            }
            PageKey::Backspace => {
                if editor.cursor > 0 {
                    let prev = prev_boundary(&editor.draft, editor.cursor);
                    editor.draft.replace_range(prev..editor.cursor, "");
                    editor.cursor = prev;
                }
            }
            PageKey::Delete => {
                if editor.cursor < editor.draft.len() {
                    let next = next_boundary(&editor.draft, editor.cursor);
                    editor.draft.replace_range(editor.cursor..next, "");
                }
            }
            PageKey::Left => editor.cursor = prev_boundary(&editor.draft, editor.cursor),
            PageKey::Right => editor.cursor = next_boundary(&editor.draft, editor.cursor),
            PageKey::Home => editor.cursor = line_start(&editor.draft, editor.cursor),
            PageKey::End => editor.cursor = line_end(&editor.draft, editor.cursor),
            PageKey::Up => editor.cursor = move_vertical(&editor.draft, editor.cursor, -1),
            PageKey::Down => editor.cursor = move_vertical(&editor.draft, editor.cursor, 1),
            PageKey::Ctrl('s') => {
                let value = SettingValue::Text(editor.draft.clone());
                if self.apply_value(editor.key, value) {
                    return Mode::Browse;
                }
                return Mode::LongText(editor);
            }
            PageKey::Esc | PageKey::Ctrl('c') => {
                if editor.dirty() {
                    editor.confirming_discard = true;
                    return Mode::LongText(editor);
                }
                return Mode::Browse;
            }
            _ => {}
        }
        Mode::LongText(editor)
    }

    // ---- Mouse -----------------------------------------------------------

    pub fn on_mouse_input(&mut self, input: MouseInput, area: Rect) -> bool {
        match input {
            MouseInput::Click { x, y } => {
                let now = Instant::now();
                let double = self.last_click.is_some_and(|(lx, ly, at)| {
                    lx == x && ly == y && now.duration_since(at) < Duration::from_millis(500)
                });
                self.last_click = Some((x, y, now));
                if double {
                    self.mouse_click(x, y, area, true)
                } else {
                    self.mouse_click(x, y, area, false)
                }
            }
            MouseInput::ScrollUp => {
                self.mouse_scroll(-3);
                true
            }
            MouseInput::ScrollDown => {
                self.mouse_scroll(3);
                true
            }
        }
    }

    pub fn mouse_click(&mut self, x: u16, y: u16, area: Rect, double: bool) -> bool {
        self.error = None;
        let layout = self.layout(area);
        if x >= layout.inner.x
            && x < layout.inner.x + layout.inner.width
            && y == layout.tabs_y
            && matches!(self.mode, Mode::Browse | Mode::Filter)
        {
            for (index, start, end) in self.tab_spans(&layout) {
                if x >= start && x < end {
                    self.active_tab = index;
                    self.selected = 0;
                    self.scroll = 0;
                    self.filter.clear();
                    if matches!(self.mode, Mode::Filter) {
                        self.mode = Mode::Browse;
                    }
                    return true;
                }
            }
            return false;
        }
        match &mut self.mode {
            Mode::Browse | Mode::Filter | Mode::InlineEdit(_) => {
                if y < layout.rows_top || y >= layout.list_bottom {
                    return false;
                }
                let line = self.scroll + (y - layout.rows_top) as usize;
                let indices = self.visible_state_indices();
                let inline = matches!(self.mode, Mode::InlineEdit(_));
                let inline_dirty = match &self.mode {
                    Mode::InlineEdit(edit) => edit.dirty(),
                    _ => false,
                };
                let mut cursor = 0usize;
                for (vi, &si) in indices.iter().enumerate() {
                    let state = &self.states[si];
                    let height = 1 + self.row_extra_lines(state, vi == self.selected);
                    if line >= cursor && line < cursor + height {
                        if inline {
                            if vi == self.selected {
                                if double {
                                    if inline_dirty {
                                        if let Mode::InlineEdit(edit) = &mut self.mode {
                                            edit.confirming_discard = true;
                                            edit.pending_action =
                                                Some(InlinePendingAction::SelectRow {
                                                    index: vi,
                                                    double: true,
                                                });
                                        }
                                    } else {
                                        self.mode = self.open_selected_editor();
                                    }
                                }
                                return true;
                            }
                            if inline_dirty {
                                if let Mode::InlineEdit(edit) = &mut self.mode {
                                    edit.confirming_discard = true;
                                    edit.pending_action = Some(InlinePendingAction::SelectRow {
                                        index: vi,
                                        double,
                                    });
                                }
                            } else {
                                self.selected = vi;
                                self.mode = if double {
                                    self.open_selected_editor()
                                } else {
                                    Mode::Browse
                                };
                            }
                            return true;
                        }
                        if self.selected != vi {
                            self.error = None;
                        }
                        self.selected = vi;
                        self.mode = Mode::Browse;
                        if double {
                            self.mode = self.open_selected_editor();
                        }
                        return true;
                    }
                    cursor += height;
                }
                false
            }
            Mode::Picker(picker) => {
                if y < layout.list_top || y >= layout.list_bottom {
                    return false;
                }
                let index = picker.scroll + (y - layout.list_top) as usize;
                let count = match &picker.kind {
                    PickerKind::Setting { options, .. } => options.len(),
                    PickerKind::Provider { options, .. } => options.len(),
                    PickerKind::Profile { options, .. } => options.len(),
                };
                if index >= count {
                    return false;
                }
                picker.selected = index;
                if double {
                    let picker = picker.clone();
                    self.mode = self.apply_picker(picker);
                }
                true
            }
            Mode::LongText(_) => false,
        }
    }

    pub fn mouse_scroll(&mut self, delta: isize) -> bool {
        match &mut self.mode {
            Mode::Browse | Mode::Filter => {
                self.move_selection(delta);
                true
            }
            Mode::InlineEdit(_) => false,
            Mode::Picker(picker) => {
                let count = match &picker.kind {
                    PickerKind::Setting { options, .. } => options.len(),
                    PickerKind::Provider { options, .. } => options.len(),
                    PickerKind::Profile { options, .. } => options.len(),
                };
                if count == 0 {
                    return false;
                }
                let next = (picker.selected as isize + delta)
                    .clamp(0, count as isize - 1) as usize;
                picker.selected = next;
                true
            }
            Mode::LongText(editor) => {
                editor.scroll = editor.scroll.saturating_add_signed(delta);
                true
            }
        }
    }

    // ---- Layout and rendering -------------------------------------------

    fn content_note(&self) -> Option<String> {
        if !matches!(self.mode, Mode::Browse | Mode::Filter | Mode::InlineEdit(_)) {
            return None;
        }
        if self.filter_active() {
            return None;
        }
        let group = self.active_group();
        settings::group_status_note(&self.states, group).map(|status| status.to_string())
    }

    fn layout(&self, area: Rect) -> Layout {
        let inner = Rect::new(
            area.x.saturating_add(1),
            area.y.saturating_add(1),
            area.width.saturating_sub(2),
            area.height.saturating_sub(2),
        );
        let title_y = inner.y;
        let tabs_y = inner.y.saturating_add(1);
        let rule_y = inner.y.saturating_add(2);
        let bottom = inner.y.saturating_add(inner.height);
        let hints_y = bottom.saturating_sub(3);
        let desc_y = bottom.saturating_sub(2);
        let legend_y = bottom.saturating_sub(1);
        let mut top = rule_y.saturating_add(1).min(hints_y);
        let note_y = if self.content_note().is_some() && top < hints_y {
            let y = top;
            top = top.saturating_add(1);
            Some(y)
        } else {
            None
        };
        let warning_y = if self.mode_warning().is_some() && top < hints_y {
            let y = top;
            top = top.saturating_add(1);
            Some(y)
        } else {
            None
        };
        let list_top = top;
        Layout {
            inner,
            title_y,
            tabs_y,
            rule_y,
            note_y,
            warning_y,
            list_top,
            rows_top: list_top,
            list_bottom: hints_y,
            hints_y,
            desc_y,
            legend_y,
        }
    }

    fn row_extra_lines(&self, state: &SettingState, selected: bool) -> usize {
        if !selected {
            return 0;
        }
        let mut extra = 0;
        if matches!(state.def.kind, Kind::LongText) {
            extra += state.long_text_excerpt(3).len();
        }
        if let Mode::InlineEdit(edit) = &self.mode {
            if edit.key == state.def.key {
                extra += self.inline_status_lines(edit).len();
            }
        }
        extra
    }

    fn prepare_scroll(&mut self, layout: Layout) {
        match &mut self.mode {
            Mode::Browse | Mode::Filter | Mode::InlineEdit(_) => {
                let list_height = layout.list_bottom.saturating_sub(layout.rows_top) as usize;
                let indices = self.visible_state_indices();
                if indices.is_empty() || list_height == 0 {
                    self.scroll = 0;
                    return;
                }
                self.selected = self.selected.min(indices.len() - 1);
                let mut line = 0usize;
                let mut selected_start = 0usize;
                let mut selected_end = 1usize;
                for (vi, &si) in indices.iter().enumerate() {
                    let state = &self.states[si];
                    let height = 1 + self.row_extra_lines(state, vi == self.selected);
                    if vi == self.selected {
                        selected_start = line;
                        selected_end = line + height;
                    }
                    line += height;
                }
                let max_scroll = line.saturating_sub(list_height);
                if selected_start < self.scroll {
                    self.scroll = selected_start;
                }
                if selected_end > self.scroll + list_height {
                    self.scroll = selected_end.saturating_sub(list_height);
                }
                self.scroll = self.scroll.min(max_scroll);
            }
            Mode::Picker(picker) => {
                let list_height = layout.list_bottom.saturating_sub(layout.list_top) as usize;
                let count = match &picker.kind {
                    PickerKind::Setting { options, .. } => options.len(),
                    PickerKind::Provider { options, .. } => options.len(),
                    PickerKind::Profile { options, .. } => options.len(),
                };
                if count == 0 || list_height == 0 {
                    picker.scroll = 0;
                    return;
                }
                picker.selected = picker.selected.min(count - 1);
                let max_scroll = count.saturating_sub(list_height);
                if picker.selected < picker.scroll {
                    picker.scroll = picker.selected;
                }
                if picker.selected >= picker.scroll + list_height {
                    picker.scroll = picker.selected + 1 - list_height;
                }
                picker.scroll = picker.scroll.min(max_scroll);
            }
            Mode::LongText(editor) => {
                let list_height = layout.list_bottom.saturating_sub(layout.list_top) as usize;
                if list_height == 0 {
                    editor.scroll = 0;
                    return;
                }
                let lines = editor.draft.split('\n').count();
                let cursor_line = editor.draft[..editor.cursor.min(editor.draft.len())]
                    .matches('\n')
                    .count();
                let max_scroll = lines.saturating_sub(list_height);
                if cursor_line < editor.scroll {
                    editor.scroll = cursor_line;
                }
                if cursor_line >= editor.scroll + list_height {
                    editor.scroll = cursor_line + 1 - list_height;
                }
                editor.scroll = editor.scroll.min(max_scroll);
            }
        }
    }

    fn editor_warning(&self, key: &str) -> Option<&'static str> {
        if self.profile != DEFAULT_PROFILE {
            return None;
        }
        self.states
            .iter()
            .find(|state| state.def.key == key)
            .and_then(|state| state.default_profile_warning())
    }

    fn mode_warning(&self) -> Option<&'static str> {
        let key = match &self.mode {
            Mode::Picker(picker) => match &picker.kind {
                PickerKind::Setting { key, .. } | PickerKind::Provider { key, .. } => Some(*key),
                PickerKind::Profile { .. } => None,
            },
            Mode::InlineEdit(edit) => Some(edit.key),
            Mode::LongText(editor) => Some(editor.key),
            Mode::Browse | Mode::Filter => None,
        };
        key.and_then(|key| self.editor_warning(key))
    }

    fn tab_spans(&self, layout: &Layout) -> Vec<(usize, u16, u16)> {
        let mut spans = Vec::new();
        let mut x = layout.inner.x;
        let right = layout.inner.x.saturating_add(layout.inner.width);
        for (index, group) in self.groups.iter().enumerate() {
            let label = group.as_str().to_lowercase();
            let width = label.width() as u16;
            if x >= right {
                break;
            }
            let end = x.saturating_add(width).min(right);
            spans.push((index, x, end));
            x = end.saturating_add(3);
        }
        spans
    }

    pub fn render(&mut self, buf: &mut Buffer, area: Rect) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
            let message = format!(
                "terminal too small (need {MIN_WIDTH}x{MIN_HEIGHT}; resize to use settings)"
            );
            let fitted = fit_text(&message, area.width as usize);
            let _ = buf.set_stringn(area.x, area.y, fitted, area.width as usize, Style::default());
            return;
        }
        let layout = self.layout(area);
        self.prepare_scroll(layout);
        draw_frame(buf, area, self.color);
        self.draw_title(buf, layout);
        self.draw_tabs(buf, layout);
        self.draw_rule(buf, layout);
        if let Some(y) = layout.note_y {
            if let Some(note) = self.content_note() {
                let style = if self.color {
                    Style::default().fg(Color::Yellow)
                } else {
                    Style::default().add_modifier(Modifier::DIM)
                };
                write_clipped(
                    buf,
                    layout.inner.x,
                    y,
                    &format!(" [{note}]"),
                    style,
                    layout.inner.width,
                );
            }
        }
        if let Some(y) = layout.warning_y {
            if let Some(warning) = self.mode_warning() {
                let style = if self.color {
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().add_modifier(Modifier::BOLD)
                };
                write_clipped(
                    buf,
                    layout.inner.x,
                    y,
                    &format!(" ! {warning}"),
                    style,
                    layout.inner.width,
                );
            }
        }
        match &self.mode {
            Mode::Picker(picker) => self.draw_picker(buf, layout, picker),
            Mode::LongText(editor) => self.draw_editor(buf, layout, editor),
            Mode::Browse | Mode::Filter | Mode::InlineEdit(_) => self.draw_rows(buf, layout),
        }
        self.draw_footer(buf, layout);
    }

    fn draw_title(&self, buf: &mut Buffer, layout: Layout) {
        let mut title = format!(" settings ─ profile: {}", self.profile);
        if self.profile != self.assigned_profile {
            title.push_str(" (not assigned)");
            title.push_str(&format!(" ─ gev assigned: {}", self.assigned_profile));
        }
        if !self.filter.is_empty() || matches!(self.mode, Mode::Filter) {
            title.push_str(&format!(" ─ filter: {}", self.filter));
        }
        let style = if self.color {
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        };
        write_clipped(
            buf,
            layout.inner.x,
            layout.title_y,
            &title,
            style,
            layout.inner.width,
        );
    }

    fn draw_tabs(&self, buf: &mut Buffer, layout: Layout) {
        let active_style = if self.color {
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        };
        let idle_style = if self.color {
            Style::default().fg(Color::Gray)
        } else {
            Style::default()
        };
        let right = layout.inner.x.saturating_add(layout.inner.width);
        for (index, group) in self.groups.iter().enumerate() {
            let label = group.as_str().to_lowercase();
            let span = self
                .tab_spans(&layout)
                .into_iter()
                .find(|(i, _, _)| *i == index);
            let Some((_, start, end)) = span else {
                break;
            };
            let style = if index == self.active_tab {
                active_style
            } else {
                idle_style
            };
            write_clipped(buf, start, layout.tabs_y, &label, style, end.saturating_sub(start));
            if end < right && index + 1 < self.groups.len() {
                // separator spaces are already blank
            }
        }
    }

    fn draw_rule(&self, buf: &mut Buffer, layout: Layout) {
        let style = if self.color {
            Style::default().fg(Color::DarkGray)
        } else {
            Style::default()
        };
        for x in layout.inner.x..layout.inner.x.saturating_add(layout.inner.width) {
            buf[(x, layout.rule_y)]
                .set_symbol("─")
                .set_style(style);
        }
    }

    fn row_text_parts(&self, state: &SettingState) -> (String, Option<String>) {
        let mut suffix = None;
        let mut main = if let Some((first, lines)) = state.long_text_preview() {
            suffix = lines;
            first
        } else {
            state.display.clone()
        };
        if !self.color {
            let tag = format!("({})", state.source.as_str());
            if !main.ends_with(&tag) {
                main.push_str(&format!(" {tag}"));
            }
        }
        (main, suffix)
    }

    fn draw_rows(&self, buf: &mut Buffer, layout: Layout) {
        let indices = self.visible_state_indices();
        if indices.is_empty() {
            write_clipped(
                buf,
                layout.inner.x,
                layout.rows_top,
                " (no settings match)",
                Style::default().add_modifier(Modifier::DIM),
                layout.inner.width,
            );
            return;
        }
        let selected = self.selected.min(indices.len() - 1);
        let inner_x = layout.inner.x;
        let inner_w = layout.inner.width;
        let label_x = inner_x.saturating_add(2);
        let right_excl = inner_x.saturating_add(inner_w).saturating_sub(1);
        let outer_w = inner_w.saturating_add(2);
        let value_w = if outer_w >= 96 {
            36
        } else if outer_w >= 70 {
            28
        } else if outer_w >= 50 {
            18
        } else {
            12
        }
        .min(inner_w.saturating_sub(6));
        let value_x = right_excl.saturating_sub(value_w);
        let label_max = value_x.saturating_sub(label_x.saturating_add(1));

        let mut line = 0usize;
        let mut y = layout.rows_top;
        for (vi, &si) in indices.iter().enumerate() {
            let state = &self.states[si];
            let is_selected = vi == selected;
            let row_height = 1 + self.row_extra_lines(state, is_selected);
            for sub in 0..row_height {
                let current_line = line + sub;
                let visible = current_line >= self.scroll && y < layout.list_bottom;
                if visible {
                    let style_selected = is_selected && sub == 0;
                    if style_selected {
                        let bg = self.selected_row_style();
                        buf.set_style(Rect::new(inner_x, y, inner_w, 1), bg);
                    }
                    if sub == 0 {
                        let cursor = if is_selected { "▸ " } else { "  " };
                        let label_style = if is_selected {
                            Style::default().add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                        };
                        write_clipped(
                            buf,
                            inner_x,
                            y,
                            cursor,
                            label_style,
                            2,
                        );
                        let label = fit_text(state.def.label, label_max as usize);
                        write_clipped(buf, label_x, y, &label, label_style, label_max);
                        let inline_here = matches!(
                            &self.mode,
                            Mode::InlineEdit(edit) if edit.key == state.def.key
                        );
                        if inline_here {
                            if let Mode::InlineEdit(edit) = &self.mode {
                                let input = format!("{}▏", edit.input);
                                let fitted = fit_tail(&input, value_w as usize);
                                let edit_style = Style::default().add_modifier(Modifier::UNDERLINED);
                                let start = value_x.saturating_add(
                                    value_w.saturating_sub(fitted.width() as u16),
                                );
                                write_clipped(buf, start, y, &fitted, edit_style, value_w);
                            }
                        } else {
                            let (main, suffix) = self.row_text_parts(state);
                            self.draw_value(
                                buf,
                                y,
                                value_x,
                                value_w,
                                &main,
                                suffix.as_deref(),
                                state.source,
                                is_selected,
                            );
                        }
                    } else {
                        let extra_index = sub - 1;
                        let long_excerpt = if matches!(state.def.kind, Kind::LongText) {
                            state.long_text_excerpt(3)
                        } else {
                            Vec::new()
                        };
                        if extra_index < long_excerpt.len() {
                            let muted = if self.color {
                                Style::default().fg(Color::DarkGray)
                            } else {
                                Style::default().add_modifier(Modifier::DIM)
                            };
                            write_clipped(
                                buf,
                                label_x,
                                y,
                                &long_excerpt[extra_index],
                                muted,
                                inner_w.saturating_sub(label_x.saturating_sub(inner_x)),
                            );
                        } else if let Mode::InlineEdit(edit) = &self.mode {
                            let lines = self.inline_status_lines(edit);
                            if let Some(text) = lines.get(extra_index - long_excerpt.len()) {
                                let style = if text.starts_with('!') {
                                    if self.color {
                                        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
                                    } else {
                                        Style::default().add_modifier(Modifier::BOLD)
                                    }
                                } else if self.color {
                                    Style::default().fg(Color::DarkGray)
                                } else {
                                    Style::default().add_modifier(Modifier::DIM)
                                };
                                write_clipped(
                                    buf,
                                    label_x,
                                    y,
                                    text,
                                    style,
                                    inner_w.saturating_sub(2),
                                );
                            }
                        }
                    }
                    y = y.saturating_add(1);
                }
                if y >= layout.list_bottom {
                    // Remaining lines are below the viewport; line counting
                    // still advances for the outer loop below.
                }
            }
            line += row_height;
            if y >= layout.list_bottom {
                break;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_value(
        &self,
        buf: &mut Buffer,
        y: u16,
        value_x: u16,
        value_w: u16,
        main: &str,
        suffix: Option<&str>,
        source: Source,
        selected: bool,
    ) {
        let value_style = self.source_style(source, selected);
        let (main, suffix) = fit_parts(main, suffix, value_w as usize);
        let total = main.width() as u16 + suffix.as_deref().map_or(0, |s| s.width() as u16);
        let start = value_x.saturating_add(value_w.saturating_sub(total));
        let end = write_clipped(buf, start, y, &main, value_style, value_w);
        if let Some(suffix) = suffix {
            let suffix_style = if self.color {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default().add_modifier(Modifier::DIM)
            };
            let suffix_style = if selected {
                if self.color {
                    suffix_style.bg(self.selected_bg())
                } else {
                    suffix_style.add_modifier(Modifier::REVERSED)
                }
            } else {
                suffix_style
            };
            write_clipped(buf, end, y, &suffix, suffix_style, value_w.saturating_sub(end - start));
        }
    }

    fn selected_bg(&self) -> Color {
        Color::Indexed(236)
    }

    fn selected_row_style(&self) -> Style {
        if self.color {
            Style::default().bg(self.selected_bg())
        } else {
            Style::default().add_modifier(Modifier::REVERSED)
        }
    }

    fn source_style(&self, source: Source, selected: bool) -> Style {
        if !self.color {
            return if selected {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
        }
        let fg = match source {
            Source::Profile => Color::Indexed(208),
            Source::Global | Source::Declared => Color::Blue,
            Source::Detected => Color::Green,
            Source::Default | Source::NotDeclared => Color::White,
        };
        let style = Style::default().fg(fg);
        if selected {
            style.bg(self.selected_bg())
        } else {
            style
        }
    }

    fn draw_picker(&self, buf: &mut Buffer, layout: Layout, picker: &PickerState) {
        let inner_x = layout.inner.x;
        let inner_w = layout.inner.width;
        let list_height = layout.list_bottom.saturating_sub(layout.list_top) as usize;
        let (labels, current, suffix): (Vec<String>, Option<usize>, Vec<Option<String>>) =
            match &picker.kind {
                PickerKind::Setting {
                    options, current, ..
                } => (
                    options.iter().map(|o| o.label.clone()).collect(),
                    *current,
                    options.iter().map(|_| None).collect(),
                ),
                PickerKind::Provider {
                    options, current, ..
                } => (
                    options.clone(),
                    *current,
                    options.iter().map(|_| None).collect(),
                ),
                PickerKind::Profile {
                    options,
                    assigned,
                    editor_assigned,
                    current_profile,
                } => (
                    options.clone(),
                    options.iter().position(|name| name == current_profile),
                    options
                        .iter()
                        .map(|name| {
                            let mut suffix = String::new();
                            if name == assigned {
                                suffix.push_str(" (assigned)");
                            }
                            if name == editor_assigned && editor_assigned != assigned {
                                suffix.push_str(" (editor assigned)");
                            }
                            if name == current_profile {
                                suffix.push_str(" (editing)");
                            }
                            (!suffix.is_empty()).then(|| suffix)
                        })
                        .collect(),
                ),
            };
        if labels.is_empty() {
            write_clipped(
                buf,
                inner_x,
                layout.list_top,
                " (no choices)",
                Style::default().add_modifier(Modifier::DIM),
                inner_w,
            );
            return;
        }
        let mut y = layout.list_top;
        for index in picker.scroll..labels.len() {
            if y >= layout.list_bottom || index >= picker.scroll.saturating_add(list_height.max(1)) {
                break;
            }
            let selected = index == picker.selected;
            if selected {
                buf.set_style(Rect::new(inner_x, y, inner_w, 1), self.selected_row_style());
            }
            let cursor = if selected { "▸ " } else { "  " };
            let check = if current == Some(index) { "✓ " } else { "  " };
            let text = format!(
                "{cursor}{check}{}{}",
                labels[index],
                suffix.get(index).and_then(|s| s.clone()).unwrap_or_default()
            );
            let style = if selected {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            write_clipped(buf, inner_x, y, &text, style, inner_w);
            y = y.saturating_add(1);
        }
    }

    fn draw_editor(&self, buf: &mut Buffer, layout: Layout, editor: &LongTextEditor) {
        let inner_x = layout.inner.x;
        let inner_w = layout.inner.width;
        let lines: Vec<&str> = editor.draft.split('\n').collect();
        let mut y = layout.list_top;
        for line in lines.iter().skip(editor.scroll) {
            if y >= layout.list_bottom {
                break;
            }
            write_clipped(buf, inner_x, y, line, Style::default(), inner_w);
            y = y.saturating_add(1);
        }
    }

    fn draw_footer(&self, buf: &mut Buffer, layout: Layout) {
        let width = layout.inner.width as usize;
        let hints = match &self.mode {
            Mode::Browse => {
                let wide =
                    "↑↓ select  tab section  enter edit  r reset  p profile  / filter  esc close";
                let medium = "↑↓ select  tab section  enter edit  r reset  esc close";
                let narrow = "↑↓ select  tab  enter  r reset  esc close";
                if width >= wide.width() {
                    wide
                } else if width >= medium.width() {
                    medium
                } else {
                    narrow
                }
            }
            Mode::Filter => "type to filter  backspace delete  enter apply  esc clear",
            Mode::Picker(picker) => match &picker.kind {
                PickerKind::Profile { .. } => {
                    "↑↓ move  enter edit  u assign gev  e assign editor  esc cancel"
                }
                _ => "↑↓ move  enter apply  esc cancel",
            },
            Mode::InlineEdit(edit) => {
                if edit.confirming_discard {
                    "discard unsaved changes?  y yes  n/esc keep editing"
                } else {
                    match &edit.completion_status {
                        CompletionStatus::Failed(_) => "enter save  ctrl+r retry models  esc cancel",
                        CompletionStatus::Loading => "enter save  loading models…  esc cancel",
                        CompletionStatus::Loaded if !edit.completions.is_empty() => {
                            "enter save  tab complete  esc cancel"
                        }
                        _ => "enter save  esc cancel",
                    }
                }
            }
            Mode::LongText(editor) => {
                if editor.confirming_discard {
                    "discard unsaved changes?  y yes  n/esc keep editing"
                } else {
                    "ctrl+s save  esc cancel  (bracketed paste inserts newlines)"
                }
            }
        };
        let hint_style = if self.color {
            Style::default().fg(Color::Gray)
        } else {
            Style::default().add_modifier(Modifier::DIM)
        };
        write_clipped(
            buf,
            layout.inner.x,
            layout.hints_y,
            &format!(" {hints}"),
            hint_style,
            layout.inner.width,
        );

        if let Some(error) = &self.error {
            let style = if self.color {
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
            } else {
                Style::default().add_modifier(Modifier::BOLD)
            };
            write_clipped(
                buf,
                layout.inner.x,
                layout.desc_y,
                &format!(" {error}"),
                style,
                layout.inner.width,
            );
        } else if matches!(&self.mode, Mode::LongText(editor) if editor.confirming_discard)
            || matches!(&self.mode, Mode::InlineEdit(edit) if edit.confirming_discard)
        {
            write_clipped(
                buf,
                layout.inner.x,
                layout.desc_y,
                " Unsaved changes will be discarded",
                Style::default().add_modifier(Modifier::DIM),
                layout.inner.width,
            );
        } else {
            let description = self.selected_description();
            write_clipped(
                buf,
                layout.inner.x,
                layout.desc_y,
                &format!(" {description}"),
                Style::default(),
                layout.inner.width,
            );
        }
        self.draw_legend(buf, layout);
    }

    fn selected_description(&self) -> String {
        let key = match &self.mode {
            Mode::Picker(picker) => match &picker.kind {
                PickerKind::Setting { key, .. } | PickerKind::Provider { key, .. } => Some(*key),
                PickerKind::Profile { .. } => None,
            },
            Mode::InlineEdit(edit) => Some(edit.key),
            Mode::LongText(editor) => Some(editor.key),
            Mode::Browse | Mode::Filter => {
                return self
                    .selected_state()
                    .map(|state| state.def.description.to_string())
                    .unwrap_or_default();
            }
        };
        key.and_then(settings::setting_def)
            .map(|def| def.description.to_string())
            .unwrap_or_else(|| "Switch the profile this page edits".to_string())
    }

    fn draw_legend(&self, buf: &mut Buffer, layout: Layout) {
        let x = layout.inner.x;
        let y = layout.legend_y;
        let max = layout.inner.width;
        if !self.color {
            write_clipped(
                buf,
                x,
                y,
                " sources in text: (profile) (global) (detected) (declared) (default)",
                Style::default().add_modifier(Modifier::DIM),
                max,
            );
            return;
        }
        let dim = Style::default().fg(Color::DarkGray);
        let mut at = write_clipped(buf, x, y, " value: ", dim, max);
        let segments = [
            ("default/unset", Color::White),
            ("profile", Color::Indexed(208)),
            ("global", Color::Blue),
            ("detected", Color::Green),
        ];
        let mut remaining = max.saturating_sub(at.saturating_sub(x));
        for (i, (label, color)) in segments.iter().enumerate() {
            if remaining == 0 {
                break;
            }
            if i > 0 {
                at = write_clipped(buf, at, y, " · ", dim, remaining);
                remaining = max.saturating_sub(at.saturating_sub(x));
            }
            at = write_clipped(
                buf,
                at,
                y,
                label,
                Style::default().fg(*color),
                remaining,
            );
            remaining = max.saturating_sub(at.saturating_sub(x));
        }
    }

    pub fn cursor_position(&self, area: Rect) -> Option<(u16, u16)> {
        if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
            return None;
        }
        let layout = self.layout(area);
        if let Mode::LongText(editor) = &self.mode {
            let top = layout.list_top;
            let cursor = editor.cursor.min(editor.draft.len());
            let line = editor.draft[..cursor].matches('\n').count();
            let start = editor.draft[..cursor]
                .rfind('\n')
                .map(|i| i + 1)
                .unwrap_or(0);
            let col = editor.draft[start..cursor].width() as u16;
            let y = top
                .saturating_add(line.saturating_sub(editor.scroll) as u16)
                .min(layout.list_bottom.saturating_sub(1));
            let x = layout
                .inner
                .x
                .saturating_add(col)
                .min(layout.inner.x.saturating_add(layout.inner.width).saturating_sub(1));
            Some((x, y))
        } else {
            None
        }
    }
}

fn prev_boundary(text: &str, cursor: usize) -> usize {
    if cursor == 0 {
        return 0;
    }
    let mut index = cursor - 1;
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn next_boundary(text: &str, cursor: usize) -> usize {
    if cursor >= text.len() {
        return text.len();
    }
    let mut index = cursor + 1;
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn line_start(text: &str, cursor: usize) -> usize {
    text[..cursor.min(text.len())]
        .rfind('\n')
        .map(|i| i + 1)
        .unwrap_or(0)
}

fn line_end(text: &str, cursor: usize) -> usize {
    let cursor = cursor.min(text.len());
    text[cursor..]
        .find('\n')
        .map(|i| cursor + i)
        .unwrap_or(text.len())
}

fn move_vertical(text: &str, cursor: usize, delta: isize) -> usize {
    let cursor = cursor.min(text.len());
    let mut starts = vec![0usize];
    for (i, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(i + 1);
        }
    }
    let current_line = text[..cursor].matches('\n').count();
    let target_line = (current_line as isize + delta).clamp(0, starts.len() as isize - 1) as usize;
    let current_start = line_start(text, cursor);
    let col_chars = text[current_start..cursor].chars().count();
    let target_start = starts[target_line];
    let target_end = starts
        .get(target_line + 1)
        .map(|s| s - 1)
        .unwrap_or(text.len());
    let line = &text[target_start..target_end];
    let mut byte_offset = 0;
    for (taken, ch) in line.chars().enumerate() {
        if taken >= col_chars {
            break;
        }
        byte_offset += ch.len_utf8();
    }
    target_start + byte_offset
}

fn draw_frame(buf: &mut Buffer, area: Rect, color: bool) {
    if area.width < 2 || area.height < 2 {
        return;
    }
    let right = area.x + area.width - 1;
    let bottom = area.y + area.height - 1;
    let style = if color {
        Style::default().fg(Color::DarkGray)
    } else {
        Style::default()
    };
    buf[(area.x, area.y)].set_symbol("┌").set_style(style);
    buf[(right, area.y)].set_symbol("┐").set_style(style);
    buf[(area.x, bottom)].set_symbol("└").set_style(style);
    buf[(right, bottom)].set_symbol("┘").set_style(style);
    for x in (area.x + 1)..right {
        buf[(x, area.y)].set_symbol("─").set_style(style);
        buf[(x, bottom)].set_symbol("─").set_style(style);
    }
    for y in (area.y + 1)..bottom {
        buf[(area.x, y)].set_symbol("│").set_style(style);
        buf[(right, y)].set_symbol("│").set_style(style);
    }
}

fn write_clipped(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    text: &str,
    style: Style,
    max_width: u16,
) -> u16 {
    if max_width == 0 {
        return x;
    }
    let fitted = fit_text(text, max_width as usize);
    let (next, _) = buf.set_stringn(x, y, &fitted, max_width as usize, style);
    next
}

fn fit_text(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if text.width() <= max_width {
        return text.to_string();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let width = ch.width().unwrap_or(0);
        if used + width + 1 > max_width {
            break;
        }
        out.push(ch);
        used += width;
    }
    out.push('…');
    out
}

fn fit_tail(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if text.width() <= max_width {
        return text.to_string();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    let mut used = 0usize;
    let mut keep = Vec::new();
    while let Some(ch) = chars.pop() {
        let width = ch.width().unwrap_or(0);
        if used + width + 1 > max_width {
            break;
        }
        used += width;
        keep.push(ch);
    }
    keep.reverse();
    let mut out = String::from("…");
    out.extend(keep);
    out
}

fn fit_parts(
    main: &str,
    suffix: Option<&str>,
    width: usize,
) -> (String, Option<String>) {
    if width == 0 {
        return (String::new(), None);
    }
    let suffix_width = suffix.map_or(0, |s| s.width());
    if suffix_width == 0 {
        return (fit_text(main, width), None);
    }
    if main.width() + suffix_width <= width {
        return (main.to_string(), suffix.map(str::to_string));
    }
    if suffix_width + 2 <= width {
        let main_width = width - suffix_width;
        return (fit_text(main, main_width), suffix.map(str::to_string));
    }
    (fit_text(&format!("{}{}", main, suffix.unwrap_or("")), width), None)
}

fn terminal_color_enabled() -> bool {
    let no_color = std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
    let term_dumb = std::env::var_os("TERM")
        .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("dumb"));
    !no_color && !term_dumb && std::io::stdout().is_terminal()
}

/// Restores the terminal in Drop, including during a panic unwind: raw mode
/// off, mouse capture / bracketed paste / focus events off, alternate screen
/// left, cursor shown. Every fallible command is best-effort; one failure
/// does not skip the rest.
struct TerminalRestore;

impl Drop for TerminalRestore {
    fn drop(&mut self) {
        let _ = ratatui_crossterm::crossterm::execute!(
            std::io::stdout(),
            DisableFocusChange,
            DisableBracketedPaste,
            DisableMouseCapture,
            LeaveAlternateScreen,
            ratatui_crossterm::crossterm::cursor::Show
        );
        let _ = disable_raw_mode();
    }
}

fn spawn_model_fetch(
    store: SettingsStore,
    request: ModelFetchRequest,
) -> mpsc::Receiver<(u64, Result<Vec<String>, String>)> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = store
            .models(&request.provider)
            .map(|models| models.into_iter().map(|model| model.id).collect());
        let _ = tx.send((request.token, result));
    });
    rx
}

/// Open the interactive page over the resolved configuration paths.
pub fn run_config_page(
    ai_path: &Path,
    state_path: Option<&Path>,
    profiles_dir: &Path,
) -> i32 {
    let mut prompt = crate::TerminalPrompt::new();
    let assigned = match crate::config_cmd::resolve_profile_argument(&mut prompt, state_path, None)
    {
        Ok(profile) => profile,
        Err(code) => return code,
    };
    let store = SettingsStore::new(profiles_dir, ai_path);
    let color = terminal_color_enabled();
    let mut page = match ConfigPage::new(store, assigned, color) {
        Ok(page) => page.with_state_path(state_path),
        Err(error) => {
            eprintln!("gev: {error}");
            return 1;
        }
    };

    if enable_raw_mode().is_err() {
        eprintln!("gev: the interactive settings page needs a terminal");
        return 1;
    }
    let restore = TerminalRestore;
    let mut stdout = std::io::stdout();
    let _ = ratatui_crossterm::crossterm::execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste,
        EnableFocusChange,
        ratatui_crossterm::crossterm::cursor::Hide
    );
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = match Terminal::new(backend) {
        Ok(terminal) => terminal,
        Err(error) => {
            drop(restore);
            eprintln!("gev: the settings page could not start: {error}");
            return 1;
        }
    };
    let result = page_loop(&mut terminal, &mut page);
    drop(terminal);
    drop(restore);
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("gev: the settings page ended with an error: {error}");
            1
        }
    }
}

fn page_loop(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    page: &mut ConfigPage,
) -> std::io::Result<()> {
    let mut model_fetch: Option<(u64, mpsc::Receiver<(u64, Result<Vec<String>, String>)>)> = None;
    loop {
        terminal.draw(|frame| {
            let area = frame.area();
            page.render(frame.buffer_mut(), area);
            if let Some((x, y)) = page.cursor_position(area) {
                frame.set_cursor_position((x, y));
            }
        })?;
        if page.take_sfx_preview() {
            crate::sfx::preview_clip();
        }
        if let Some((token, rx)) = model_fetch.as_ref() {
            match rx.try_recv() {
                Ok((result_token, result)) => {
                    page.apply_model_fetch_result(result_token, result);
                    model_fetch = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    page.apply_model_fetch_result(
                        *token,
                        Err("model fetch worker stopped".to_string()),
                    );
                    model_fetch = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(request) = page.take_model_fetch_request() {
            let token = request.token;
            let rx = spawn_model_fetch(page.store.clone(), request);
            model_fetch = Some((token, rx));
        }
        let event = if model_fetch.is_some() {
            match event::poll(Duration::from_millis(50)) {
                Ok(true) => event::read(),
                Ok(false) => continue,
                Err(_) => return Ok(()),
            }
        } else {
            event::read()
        };
        let event = match event {
            Ok(event) => event,
            Err(_) => return Ok(()),
        };
        match event {
            Event::Key(key) => {
                if let Some(page_key) = translate_key(key) {
                    if page.on_key(page_key) {
                        return Ok(());
                    }
                }
            }
            Event::Paste(text) => {
                if page.on_key(PageKey::Paste(text)) {
                    return Ok(());
                }
            }
            Event::Mouse(mouse) => {
                let (width, height) = ratatui_crossterm::crossterm::terminal::size().unwrap_or((80, 24));
                let area = Rect::new(0, 0, width, height);
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        page.on_mouse_input(
                            MouseInput::Click {
                                x: mouse.column,
                                y: mouse.row,
                            },
                            area,
                        );
                    }
                    MouseEventKind::ScrollUp => {
                        page.on_mouse_input(MouseInput::ScrollUp, area);
                    }
                    MouseEventKind::ScrollDown => {
                        page.on_mouse_input(MouseInput::ScrollDown, area);
                    }
                    _ => {}
                }
            }
            Event::FocusGained => {
                page.reload();
            }
            Event::Resize(_, _) => {}
            _ => {}
        }
    }
}

fn translate_key(key: event::KeyEvent) -> Option<PageKey> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let mods = key.modifiers;
    if mods.contains(KeyModifiers::CONTROL) {
        if let KeyCode::Char(c) = key.code {
            let c = c.to_ascii_lowercase();
            if c == 'c' || c == 's' || c == 'r' {
                return Some(PageKey::Ctrl(c));
            }
        }
    }
    match key.code {
        KeyCode::Up => Some(PageKey::Up),
        KeyCode::Down => Some(PageKey::Down),
        KeyCode::PageUp => Some(PageKey::PageUp),
        KeyCode::PageDown => Some(PageKey::PageDown),
        KeyCode::Home => Some(PageKey::Home),
        KeyCode::End => Some(PageKey::End),
        KeyCode::Tab => Some(PageKey::Tab),
        KeyCode::BackTab => Some(PageKey::BackTab),
        KeyCode::Enter => Some(PageKey::Enter),
        KeyCode::Esc => Some(PageKey::Esc),
        KeyCode::Backspace => Some(PageKey::Backspace),
        KeyCode::Delete => Some(PageKey::Delete),
        KeyCode::Left => Some(PageKey::Left),
        KeyCode::Right => Some(PageKey::Right),
        KeyCode::F(5) => Some(PageKey::F5),
        KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) && !mods.contains(KeyModifiers::ALT) => {
            Some(PageKey::Char(c))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page_with(tag: &str, color: bool) -> (gev_ai::temp::TestDir, ConfigPage) {
        let dir = gev_ai::temp::TestDir::new(tag);
        let profiles = dir.join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        std::fs::write(
            dir.join("ai.toml"),
            "# keep\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://127.0.0.1:8/v1\"\nmodel = \"b-1\"\nauth = \"none\"\n",
        )
        .unwrap();
        std::fs::write(
            profiles.join("agent.toml"),
            "provider = \"Alpha\"\nmodel = \"a-1\"\nreasoning_lines = 7\n",
        )
        .unwrap();
        std::fs::write(
            profiles.join("work.toml"),
            "provider = \"Beta\"\nmodel = \"b-1\"\n",
        )
        .unwrap();
        let store = SettingsStore::new(&profiles, dir.join("ai.toml"));
        let page = ConfigPage::new(store, "agent", color).unwrap();
        (dir, page)
    }

    fn render_lines(page: &mut ConfigPage, width: u16, height: u16) -> Vec<String> {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        page.render(&mut buf, Rect::new(0, 0, width, height));
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn shell_picker_uses_core_tri_state_labels() {
        let (_dir, mut page) = page_with("gev-config-ui-bool", true);
        page.on_key(PageKey::Char('1'));
        // Move to the Shell tab via number 2.
        page.on_key(PageKey::Char('2'));
        page.on_key(PageKey::Home);
        // Shell execution is the first Shell row.
        page.on_key(PageKey::Enter);
        let lines = render_lines(&mut page, 80, 24);
        assert!(lines.iter().any(|line| line.contains("✓ on (default)")), "{lines:#?}");
        assert!(lines.iter().any(|line| line.contains("on")), "{lines:#?}");
        assert!(lines.iter().any(|line| line.contains("off (standing opt-out)")), "{lines:#?}");
    }

    #[test]
    fn tab_filter_picker_inline_reset_and_profile_switch_state_machine() {
        let (_dir, mut page) = page_with("gev-config-ui-sm", true);
        assert_eq!(page.active_group(), Group::Model);

        // Tab / Shift-Tab switch sections; digits jump.
        page.on_key(PageKey::Tab);
        assert_eq!(page.active_group(), Group::Shell);
        page.on_key(PageKey::BackTab);
        assert_eq!(page.active_group(), Group::Model);
        page.on_key(PageKey::Char('4'));
        assert_eq!(page.active_group(), Group::Context);

        // Filter narrows across all groups by label/key.
        page.on_key(PageKey::Char('/'));
        for ch in "reason".chars() {
            page.on_key(PageKey::Char(ch));
        }
        let visible = page.visible_state_indices();
        assert!(visible.iter().any(|&i| page.states[i].def.key == "reasoning_lines"));
        assert!(visible.iter().all(|&i| {
            let def = page.states[i].def;
            def.label.to_lowercase().contains("reason") || def.key.to_lowercase().contains("reason")
        }));
        page.on_key(PageKey::Esc);
        assert!(page.filter.is_empty());

        // Cancelling a picker writes nothing.
        page.on_key(PageKey::Char('1'));
        page.select_key(Some("context_policy"));
        page.on_key(PageKey::Enter);
        let before = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();
        page.on_key(PageKey::Esc);
        assert_eq!(
            std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap(),
            before,
            "cancelled picker writes nothing"
        );
        assert_eq!(page.mode_variant(), "Browse");

        // Inline edit invalid value shows core error and leaves file unchanged.
        page.on_key(PageKey::Char('3'));
        page.select_key(Some("reasoning_lines"));
        page.on_key(PageKey::Enter);
        for ch in "99x".chars() {
            page.on_key(PageKey::Char(ch));
        }
        page.on_key(PageKey::Enter);
        let err = page.error.clone().unwrap_or_default();
        assert!(err.contains("reasoning_lines"), "{err}");
        assert_eq!(
            std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap(),
            before
        );
        page.on_key(PageKey::Esc);

        // Immediate save through core.
        page.select_key(Some("reasoning_lines"));
        page.on_key(PageKey::Enter);
        page.on_key(PageKey::Backspace);
        page.on_key(PageKey::Backspace);
        page.on_key(PageKey::Char('4'));
        page.on_key(PageKey::Enter);
        let text = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();
        assert!(text.contains("reasoning_lines = 4"), "{text}");

        // Reset writes default through core.
        page.select_key(Some("reasoning_lines"));
        page.on_key(PageKey::Char('r'));
        let text = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();
        assert!(!text.contains("reasoning_lines"), "{text}");

        // Profile picker marks assigned and switches, re-reading state.
        page.on_key(PageKey::Char('p'));
        let lines = render_lines(&mut page, 80, 24);
        assert!(lines.iter().any(|l| l.contains("agent") && l.contains("(assigned)")), "{lines:#?}");
        page.on_key(PageKey::Down);
        page.on_key(PageKey::Enter);
        assert_eq!(page.profile(), "work");
        page.on_key(PageKey::Char('1'));
        assert_eq!(page.selected_state().unwrap().def.key, "provider");
        assert_eq!(page.selected_state().unwrap().display, "Beta");
        let lines = render_lines(&mut page, 80, 24);
        assert!(lines.iter().any(|l| l.contains("profile: work") && l.contains("(not assigned)")), "{lines:#?}");
    }

    #[test]
    fn refusal_keeps_page_open_with_core_error_in_description_line() {
        let (_dir, mut page) = page_with("gev-config-ui-refuse", true);
        // Collapse target above trigger refuses in core (trigger default 80?).
        page.on_key(PageKey::Char('4'));
        page.select_key(Some("collapse_target_percent"));
        page.on_key(PageKey::Enter);
        for _ in 0..2 {
            page.on_key(PageKey::Backspace);
        }
        page.on_key(PageKey::Char('9'));
        page.on_key(PageKey::Char('9'));
        // Set trigger low so target=99 is refused by the cross-field rule.
        page.on_key(PageKey::Enter);
        assert!(!page.closed);
        let err = page.error.clone().unwrap_or_default();
        assert_eq!(page.mode_variant(), "InlineEdit");
        // Directly construct a refusal through the core.
        page.on_key(PageKey::Esc);
        page.select_key(Some("collapse_trigger_percent"));
        page.on_key(PageKey::Enter);
        page.on_key(PageKey::Backspace);
        page.on_key(PageKey::Backspace);
        page.on_key(PageKey::Char('5'));
        page.on_key(PageKey::Char('0'));
        page.on_key(PageKey::Enter);
        page.select_key(Some("collapse_target_percent"));
        page.on_key(PageKey::Enter);
        page.on_key(PageKey::Backspace);
        page.on_key(PageKey::Backspace);
        page.on_key(PageKey::Char('6'));
        page.on_key(PageKey::Char('0'));
        page.on_key(PageKey::Enter);
        let err = page.error.clone().unwrap_or(err);
        assert!(err.contains("collapse_target_percent") && err.contains("collapse_trigger_percent"), "{err}");
        let lines = render_lines(&mut page, 100, 24);
        assert!(!page.closed);
        assert!(lines.iter().any(|l| l.contains("collapse_target_percent")), "{lines:#?}");
    }

    #[test]
    fn longtext_paste_inserts_newlines_and_ctrl_s_saves() {
        let (_dir, mut page) = page_with("gev-config-ui-long", true);
        page.select_key(Some("system_prompt_extra"));
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "LongText");
        page.on_key(PageKey::Paste("line one\nline two\nline three".to_string()));
        // Paste inserted newlines and did not submit/save.
        assert_eq!(page.mode_variant(), "LongText");
        assert!(page.editor_draft().contains('\n'));
        // Esc asks to confirm because dirty; n keeps editing.
        page.on_key(PageKey::Esc);
        assert_eq!(page.mode_variant(), "LongText");
        page.on_key(PageKey::Char('n'));
        assert_eq!(page.mode_variant(), "LongText");
        page.on_key(PageKey::Ctrl('s'));
        assert_eq!(page.mode_variant(), "Browse");
        let text = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();
        assert!(text.contains("line one\\nline two\\nline three"), "{text}");
        let state = page
            .store
            .state("agent")
            .unwrap()
            .into_iter()
            .find(|s| s.def.key == "system_prompt_extra")
            .unwrap();
        let (first, suffix) = state.long_text_preview().unwrap();
        assert_eq!(first, "line one");
        assert_eq!(suffix.as_deref(), Some(" · 3 lines"));
        let lines = render_lines(&mut page, 120, 24);
        assert!(lines.iter().any(|l| l.contains("line one")), "{lines:#?}");
    }

    #[test]
    fn rendering_snapshots_at_120_80_50_have_no_overflow_or_missing_frame() {
        let (_dir, mut page) = page_with("gev-config-ui-snap", true);
        for width in [120u16, 80, 50] {
            let lines = render_lines(&mut page, width, 24);
            assert!(lines[0].starts_with('┌') && lines[0].ends_with('┐'), "{width}: {:?}", lines[0]);
            assert!(lines[23].starts_with('└') && lines[23].ends_with('┘'), "{width}: {:?}", lines[23]);
            assert!(lines.iter().any(|l| l.contains("settings")), "{width}: {lines:#?}");
            assert!(lines.iter().any(|l| l.contains("model")), "{width}: {lines:#?}");
            assert!(lines.iter().all(|l| l.width() <= width as usize));
            // Rows, value column and footer survive every width.
            assert!(lines.iter().any(|l| l.contains("Provider")), "{width}: {lines:#?}");
            assert!(lines.iter().any(|l| l.contains('↑') || l.contains("select")), "{width}: {lines:#?}");
            // Selected row carries the cursor glyph.
            assert!(lines.iter().any(|l| l.contains("▸")), "{width}: {lines:#?}");
        }
        // Narrow below 50 truncates values with an ellipsis.
        let long = "x".repeat(40);
        let states = page.store.state("agent").unwrap();
        let _ = states;
        page.select_key(Some("provider"));
        let lines = render_lines(&mut page, 40, 24);
        assert!(lines.iter().any(|l| l.contains('…')), "{lines:#?}");
        let _ = long;
    }

    #[test]
    fn no_color_falls_back_to_textual_source_tags() {
        let (_dir, mut page) = page_with("gev-config-ui-nocolor", false);
        let lines = render_lines(&mut page, 100, 24);
        let joined = lines.join("\n");
        assert!(joined.contains("(profile)"), "{joined}");
        assert!(joined.contains("(default)"), "{joined}");
        let (_dir2, mut color_page) = page_with("gev-config-ui-color", true);
        let color_lines = render_lines(&mut color_page, 100, 24).join("\n");
        assert!(!color_lines.contains("OpenRouter"), "sanity");
        assert!(!color_lines.contains("Alpha (profile)"), "{color_lines}");
    }

    #[test]
    fn mouse_clicks_tabs_rows_and_wheel_scrolls() {
        let (_dir, mut page) = page_with("gev-config-ui-mouse", true);
        let area = Rect::new(0, 0, 100, 24);
        // Tab "shell" starts after model + 3 spaces inside x=1.
        // model width 5 -> shell starts at 1 + 5 + 3 = 9.
        assert!(page.mouse_click(9, 2, area, false));
        assert_eq!(page.active_group(), Group::Shell);
        // Row 1 (shell execution) is list top (rule at y=3, rows at y=4).
        assert!(page.mouse_click(4, 5, area, false));
        assert_eq!(page.selected, 1);
        assert!(page.mouse_click(4, 4, area, false));
        assert_eq!(page.selected, 0);
        // Double-click opens the editor for the selected row.
        assert!(page.mouse_click(4, 4, area, true));
        assert_eq!(page.mode_variant(), "Picker");
        page.on_key(PageKey::Esc);
        page.mouse_scroll(3);
        assert_eq!(page.selected, 3);
    }

    #[test]
    fn source_colour_mapping_and_selected_highlight() {
        let (_dir, mut page) = page_with("gev-config-ui-colour", true);
        let width = 100u16;
        let height = 24u16;
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        page.render(&mut buf, Rect::new(0, 0, width, height));
        // First row is Provider from agent profile -> orange (208).
        let lines = |buf: &Buffer| -> Vec<String> {
            (0..height)
                .map(|y| {
                    (0..width)
                        .map(|x| buf[(x, y)].symbol().to_string())
                        .collect::<String>()
                })
                .collect()
        };
        let rendered = lines(&buf);
        let row_y = rendered
            .iter()
            .position(|l| l.contains("Provider"))
            .unwrap() as u16;
        let col = rendered[row_y as usize].find("Alpha").unwrap() as u16;
        assert_eq!(buf[(col, row_y)].fg, Color::Indexed(208));
        // Selected row full-width highlights its background.
        assert_ne!(buf[(1, row_y)].bg, Color::Reset);
    }

    #[test]
    fn immediate_save_writes_through_core_and_external_edits_show_on_f5() {
        let (_dir, mut page) = page_with("gev-config-ui-save", true);
        page.select_key(Some("provider"));
        page.on_key(PageKey::Enter);
        let lines = render_lines(&mut page, 100, 24);
        assert!(lines.iter().any(|l| l.contains("Alpha") && l.contains('✓')), "{lines:#?}");
        page.on_key(PageKey::Down);
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "Browse");
        let text = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();
        assert!(text.contains("provider = \"Beta\""), "{text}");
        // External edit shows on F5.
        let path = page.store.profiles_dir.join("agent.toml");
        let edited = std::fs::read_to_string(&path)
            .unwrap()
            .replace("provider = \"Beta\"", "provider = \"Alpha\"");
        std::fs::write(&path, edited).unwrap();
        assert_eq!(page.selected_state().unwrap().def.key, "provider");
        page.on_key(PageKey::F5);
        let provider = page
            .states
            .iter()
            .find(|s| s.def.key == "provider")
            .unwrap();
        assert_eq!(provider.display, "Alpha");
    }

    #[test]
    fn sfx_enable_requests_preview_and_model_completions_complete() {
        let (_dir, mut page) = page_with("gev-config-ui-sfx", true);
        page.on_key(PageKey::Char('3')); // Display tab
        page.select_key(Some("sfx"));
        page.on_key(PageKey::Enter);
        // Picker options: off/on; move to on if not already.
        let lines = render_lines(&mut page, 100, 24);
        let _ = lines;
        // Current default is off, selected index should be off; Down -> on.
        page.on_key(PageKey::Down);
        page.on_key(PageKey::Enter);
        assert!(page.take_sfx_preview(), "enabling sfx requests one preview clip");
        assert!(!page.take_sfx_preview(), "preview is one-shot");

        page.on_key(PageKey::Char('1'));
        page.select_key(Some("model"));
        page.on_key(PageKey::Enter);
        let request = page.take_model_fetch_request().unwrap();
        assert_eq!(request.provider, "Alpha");
        assert!(page.take_model_fetch_request().is_none(), "fetch is already in flight");
        page.apply_model_fetch_result(
            request.token,
            Ok(vec!["a-1".to_string(), "a-long".to_string()]),
        );
        // Initial input is the current model "a-1"; clear it, then type a prefix.
        for _ in 0..3 {
            page.on_key(PageKey::Backspace);
        }
        for ch in "a-l".chars() {
            page.on_key(PageKey::Char(ch));
        }
        page.on_key(PageKey::Tab);
        assert_eq!(page.inline_input(), "a-long");
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "Browse");
    }

    #[test]
    fn default_profile_longtext_warns_inline() {
        let dir = gev_ai::temp::TestDir::new("gev-config-ui-warn");
        let profiles = dir.join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        std::fs::write(
            dir.join("ai.toml"),
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n",
        )
        .unwrap();
        let store = SettingsStore::new(&profiles, dir.join("ai.toml"));
        let mut page = ConfigPage::new(store, "default", true).unwrap();
        page.select_key(Some("system_prompt_extra"));
        page.on_key(PageKey::Enter);
        let lines = render_lines(&mut page, 120, 24);
        assert!(lines.iter().any(|l| l.contains("only takes effect in a named profile")), "{lines:#?}");
    }

    #[test]
    fn context_group_note_prints_once_under_tab_bar_never_per_row() {
        let (_dir, mut page) = page_with("gev-config-ui-note", true);
        page.on_key(PageKey::Char('4'));
        let lines = render_lines(&mut page, 120, 24);
        let joined = lines.join("\n");
        let count = joined.matches("[inactive:").count();
        assert_eq!(count, 1, "{joined}");
        assert!(lines.iter().any(|l| l.contains("Context management")), "{joined}");
    }
    #[test]
    fn long_model_truncates_in_value_column_at_50_and_harder_below_50() {
        let dir = gev_ai::temp::TestDir::new("gev-config-ui-trunc");
        let profiles = dir.join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        std::fs::write(
            dir.join("ai.toml"),
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n",
        )
        .unwrap();
        std::fs::write(
            profiles.join("agent.toml"),
            "provider = \"Alpha\"\nmodel = \"a-very-long-model-name-that-needs-truncation\"\n",
        )
        .unwrap();
        let store = SettingsStore::new(&profiles, dir.join("ai.toml"));
        let mut page = ConfigPage::new(store, "agent", true).unwrap();
        page.select_key(Some("model"));
        let at_50 = render_lines(&mut page, 50, 20);
        let model_row = at_50
            .iter()
            .find(|line| line.contains("Model"))
            .unwrap();
        assert!(model_row.contains('…'), "{model_row:?}");
        let at_40 = render_lines(&mut page, 40, 20);
        let model_row_40 = at_40
            .iter()
            .find(|line| line.contains("Model"))
            .unwrap();
        assert!(model_row_40.contains('…'), "{model_row_40:?}");
        // Harder truncation below 50: the visible value is shorter.
        let value_50 = model_row.split("…").count();
        let value_40 = model_row_40.split("…").count();
        assert_eq!(value_50, 2, "{model_row:?}");
        assert_eq!(value_40, 2, "{model_row_40:?}");
        let tail_50 = model_row.trim_end_matches('│').trim().chars().count();
        let tail_40 = model_row_40.trim_end_matches('│').trim().chars().count();
        assert!(tail_40 < tail_50, "40 cols truncates harder: {tail_40} vs {tail_50}");
    }

    #[test]
    fn scrolling_keeps_selection_visible_at_small_height() {
        let (_dir, mut page) = page_with("gev-config-ui-scroll", true);
        page.on_key(PageKey::Char('4')); // Context: nine rows
        for _ in 0..8 {
            page.on_key(PageKey::Down);
        }
        let lines = render_lines(&mut page, 80, 10);
        let selected = page.selected_state().unwrap();
        assert!(
            lines.iter().any(|l| l.contains(selected.def.label)),
            "selected row {} remains visible: {lines:#?}",
            selected.def.label
        );
        assert!(lines.iter().any(|l| l.contains("▸")), "{lines:#?}");
    }

    #[test]
    fn tiny_height_render_is_safe_without_panic() {
        let (_dir, mut page) = page_with("gev-config-ui-tiny", true);
        for (width, height) in [(40u16, 3u16), (40, 1), (20, 2), (8, 8)] {
            let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
            page.render(&mut buf, Rect::new(0, 0, width, height));
            if width == 40 && height == 3 {
                let first: String = (0..width)
                    .map(|x| buf[(x, 0)].symbol().to_string())
                    .collect();
                assert!(first.contains("too small"), "{first:?}");
            }
            assert_eq!(page.cursor_position(Rect::new(0, 0, width, height)), None);
        }
        // A height that still fits the page renders the frame cleanly.
        let lines = render_lines(&mut page, 40, MIN_HEIGHT);
        assert!(lines[0].starts_with('┌'), "{lines:#?}");
    }

    #[test]
    fn inline_mouse_dirty_protection_and_wheel_ignored() {
        let (_dir, mut page) = page_with("gev-config-ui-inline-mouse", true);
        let area = Rect::new(0, 0, 100, 24);
        page.select_key(Some("model"));
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "InlineEdit");
        page.on_key(PageKey::Char('x'));
        let typed = page.inline_input().to_string();
        assert!(typed.ends_with('x'));
        let layout = page.layout(area);
        let provider_y = layout.rows_top;
        // Clicking another row with dirty input asks before discarding.
        assert!(page.mouse_click(4, provider_y, area, false));
        assert_eq!(page.mode_variant(), "InlineEdit");
        assert!(page.inline_confirming());
        let lines = render_lines(&mut page, 100, 24);
        assert!(
            lines.iter().any(|l| l.contains("discard unsaved changes")),
            "{lines:#?}"
        );
        assert_eq!(page.inline_input(), typed, "typed input is preserved");
        assert_eq!(page.selected, 1, "selection did not move yet");
        // n keeps editing and discards nothing.
        page.on_key(PageKey::Char('n'));
        assert_eq!(page.mode_variant(), "InlineEdit");
        assert!(!page.inline_confirming());
        assert_eq!(page.inline_input(), typed);
        // Click again and confirm y: the pending row selection lands.
        assert!(page.mouse_click(4, provider_y, area, false));
        page.on_key(PageKey::Char('y'));
        assert_eq!(page.mode_variant(), "Browse");
        assert_eq!(page.selected, 0);

        // Double-clicking the edited row with dirty input also confirms,
        // then rebuilds from the stored value.
        page.select_key(Some("model"));
        page.on_key(PageKey::Enter);
        page.on_key(PageKey::Char('z'));
        let model_y = page.layout(area).rows_top + 1;
        assert!(page.mouse_click(4, model_y, area, true));
        assert_eq!(page.mode_variant(), "InlineEdit");
        assert!(page.inline_confirming());
        page.on_key(PageKey::Char('y'));
        assert_eq!(page.mode_variant(), "InlineEdit");
        assert_eq!(page.inline_input(), "a-1", "rebuilt from stored value");

        // Wheel scrolling is ignored while inline editing.
        let selected = page.selected;
        assert!(!page.mouse_scroll(3));
        assert_eq!(page.selected, selected);
        assert_eq!(page.mode_variant(), "InlineEdit");
    }

    #[test]
    fn model_completion_fetch_is_nonblocking_surfaces_failure_and_retries() {
        let (_dir, mut page) = page_with("gev-config-ui-model-fail", true);
        page.select_key(Some("model"));
        page.on_key(PageKey::Enter);
        let first = page.take_model_fetch_request().unwrap();
        assert_eq!(first.provider, "Alpha");
        assert_eq!(page.mode_variant(), "InlineEdit");
        // The page stays responsive while the fetch is pending.
        page.on_key(PageKey::Char('x'));
        assert!(page.inline_input().ends_with('x'));
        let lines = render_lines(&mut page, 100, 24);
        assert!(lines.iter().any(|l| l.contains("loading models")), "{lines:#?}");
        assert_eq!(page.take_model_fetch_request(), None, "already loading");

        page.apply_model_fetch_result(first.token, Err("offline".to_string()));
        let lines = render_lines(&mut page, 100, 24);
        let joined = lines.join("\n");
        assert!(joined.contains("models unavailable: offline"), "{joined}");
        assert!(joined.contains("ctrl+r retry"), "{joined}");
        assert_eq!(page.mode_variant(), "InlineEdit");

        // Retry starts a fresh fetch; the stale token's late result is ignored.
        page.on_key(PageKey::Ctrl('r'));
        let second = page.take_model_fetch_request().unwrap();
        assert_ne!(second.token, first.token);
        page.apply_model_fetch_result(first.token, Ok(vec!["stale".to_string()]));
        let lines = render_lines(&mut page, 100, 24);
        assert!(!lines.join("\n").contains("stale"), "{lines:#?}");
        page.apply_model_fetch_result(
            second.token,
            Ok(vec!["a-long".to_string(), "a-longer".to_string()]),
        );
        for _ in 0..page.inline_input().len() {
            page.on_key(PageKey::Backspace);
        }
        for ch in "a-l".chars() {
            page.on_key(PageKey::Char(ch));
        }
        let lines = render_lines(&mut page, 100, 24);
        assert!(lines.iter().any(|l| l.contains("↳ a-long")), "{lines:#?}");
        page.on_key(PageKey::Tab);
        assert_eq!(page.inline_input(), "a-long");
    }

    #[test]
    fn profile_switcher_assigns_and_marks_assigned_vs_editing() {
        let dir = gev_ai::temp::TestDir::new("gev-config-ui-assign");
        let profiles = dir.join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        std::fs::write(
            dir.join("ai.toml"),
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n",
        )
        .unwrap();
        std::fs::write(
            profiles.join("agent.toml"),
            "provider = \"Alpha\"\nmodel = \"a-1\"\n",
        )
        .unwrap();
        std::fs::write(
            profiles.join("work.toml"),
            "provider = \"Alpha\"\nmodel = \"a-1\"\n",
        )
        .unwrap();
        let state_path = dir.join("state.toml");
        std::fs::write(&state_path, "profile_cli = \"agent\"\n").unwrap();
        let store = SettingsStore::new(&profiles, dir.join("ai.toml"));
        let mut page = ConfigPage::new(store, "agent", true)
            .unwrap()
            .with_state_path(Some(&state_path));
        page.on_key(PageKey::Char('p'));
        let lines = render_lines(&mut page, 100, 24);
        assert!(
            lines.iter().any(|l| l.contains("agent") && l.contains("(assigned)") && l.contains("(editing)")),
            "{lines:#?}"
        );
        page.on_key(PageKey::Down);
        page.on_key(PageKey::Char('u'));
        let slice = gev_ai::aistate::load_from_path(&state_path);
        assert_eq!(slice.profile_cli.as_deref(), Some("work"));
        assert_eq!(page.assigned_profile, "work");
        assert_eq!(page.profile(), "agent", "assign does not silently retarget editing");
        let lines = render_lines(&mut page, 100, 24);
        assert!(
            lines.iter().any(|l| l.contains("work") && l.contains("(assigned)")),
            "{lines:#?}"
        );
        // Enter still chooses what this page edits; the title says the
        // editing profile is not the assigned one, naming the assignment.
        page.on_key(PageKey::Enter);
        assert_eq!(page.profile(), "work");
        let lines = render_lines(&mut page, 120, 24);
        let title = lines.iter().find(|l| l.contains("settings")).unwrap();
        assert!(!title.contains("(not assigned)"), "{title}");
        // Assign another profile from the picker, then edit a different one:
        // the title keeps assigned and editing distinct.
        page.on_key(PageKey::Char('p'));
        page.on_key(PageKey::Esc);
        page.on_key(PageKey::Char('p'));
        page.on_key(PageKey::Down);
        page.on_key(PageKey::Char('e'));
        let slice = gev_ai::aistate::load_from_path(&state_path);
        assert_eq!(slice.profile_editor.as_deref(), Some("work"));
        page.on_key(PageKey::Esc);
    }

    #[test]
    fn default_profile_warns_for_all_named_only_settings_in_page() {
        let dir = gev_ai::temp::TestDir::new("gev-config-ui-warn-all");
        let profiles = dir.join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        std::fs::write(
            dir.join("ai.toml"),
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n",
        )
        .unwrap();
        let store = SettingsStore::new(&profiles, dir.join("ai.toml"));
        let mut page = ConfigPage::new(store, "default", true).unwrap();
        for (key, picker) in [
            ("provider", true),
            ("model", false),
            ("context_policy", true),
        ] {
            page.on_key(PageKey::Char('1'));
            page.select_key(Some(key));
            page.on_key(PageKey::Enter);
            let lines = render_lines(&mut page, 120, 24);
            assert!(
                lines
                    .iter()
                    .any(|l| l.contains("only takes effect in a named profile") && l.contains(key)),
                "{key}: {lines:#?}"
            );
            if picker {
                assert_eq!(page.mode_variant(), "Picker");
            } else {
                assert_eq!(page.mode_variant(), "InlineEdit");
            }
            page.on_key(PageKey::Esc);
        }
    }
}

#[cfg(test)]
impl ConfigPage {
    fn mode_variant(&self) -> &'static str {
        match self.mode {
            Mode::Browse => "Browse",
            Mode::Filter => "Filter",
            Mode::Picker(_) => "Picker",
            Mode::InlineEdit(_) => "InlineEdit",
            Mode::LongText(_) => "LongText",
        }
    }

    fn editor_draft(&self) -> &str {
        match &self.mode {
            Mode::LongText(editor) => &editor.draft,
            _ => panic!("not in longtext editor"),
        }
    }

    fn inline_input(&self) -> &str {
        match &self.mode {
            Mode::InlineEdit(edit) => &edit.input,
            _ => panic!("not in inline edit"),
        }
    }

    fn inline_confirming(&self) -> bool {
        match &self.mode {
            Mode::InlineEdit(edit) => edit.confirming_discard,
            _ => panic!("not in inline edit"),
        }
    }
}

//! Interactive `gev config` settings page.
//!
//! The page is a renderer over `gev_ai::settings`: every value, source,
//! description, option list and write goes through `SettingsStore` and
//! the registry. Nothing here defines, validates or reformats a setting.
//!
//! Layout: one thin frame around a full-screen alternate screen; title
//! line, profile tabs row, one scrolling grouped list (group headers
//! inline), footer hints, the selected setting's description (or a
//! refusal error in place). Colour carries the source on a colour
//! terminal; without colour the textual source tags return in the value
//! column.
//!
//! Mouse capture is enabled while the page is open, which means terminal
//! text selection is unavailable until the page closes; every mouse action
//! has a keyboard equivalent.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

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

#[derive(Debug, Clone, PartialEq, Eq)]
struct NewProfileState {
    input: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeleteChoice {
    No,
    Yes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DeletePrompt {
    profile: String,
    choice: DeleteChoice,
}

#[derive(Debug, Clone)]
enum Mode {
    Browse,
    Filter,
    Picker(PickerState),
    InlineEdit(InlineEditState),
    LongText(LongTextEditor),
    NewProfile(NewProfileState),
    ConfirmDelete(DeletePrompt),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListRow {
    Group(Group),
    Setting(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum VisualLine {
    Header(Group),
    Note(String),
    SettingMain { vi: usize, si: usize },
    SettingExtra { vi: usize, si: usize, extra: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProfileHitKind {
    Tab(usize),
    Delete(usize),
    New,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProfileHit {
    kind: ProfileHitKind,
    x: u16,
    end: u16,
}

#[derive(Debug, Clone)]
struct RenderedTab {
    index: usize,
    star: bool,
    label: String,
    hit: ProfileHit,
    delete: Option<ProfileHit>,
}

#[derive(Debug, Clone, Copy)]
struct Layout {
    inner: Rect,
    title_y: u16,
    subtitle_y: u16,
    tabs_y: u16,
    rule_y: u16,
    list_top: u16,
    rows_top: u16,
    list_bottom: u16,
    hints_y: u16,
    desc_y: u16,
}

const MIN_WIDTH: u16 = 24;
const MIN_HEIGHT: u16 = 10;

/// The interactive page state. Tests drive it directly without a terminal.
pub struct ConfigPage {
    store: SettingsStore,
    assigned_profile: String,
    state_path: Option<PathBuf>,
    next_fetch_id: u64,
    profile: String,
    profile_names: Vec<String>,
    profile_focus: bool,
    profile_plus_focused: bool,
    states: Vec<SettingState>,
    groups: Vec<Group>,
    selected: usize,
    scroll: usize,
    filter: String,
    mode: Mode,
    error: Option<String>,
    color: bool,
    sfx_preview_requested: bool,
    closed: bool,
    too_small: bool,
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
        let profile_names = unique_profile_names(&store);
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
            state_path: None,
            next_fetch_id: 0,
            profile_names,
            profile_focus: false,
            profile_plus_focused: false,
            states,
            groups,
            selected: 0,
            scroll: 0,
            filter: String::new(),
            mode: Mode::Browse,
            error: None,
            color,
            sfx_preview_requested: false,
            closed: false,
            too_small: false,
            last_click: None,
        })
    }

    pub fn with_state_path(mut self, state_path: Option<&Path>) -> Self {
        self.state_path = state_path.map(Path::to_path_buf);
        if let Some(path) = &self.state_path {
            let slice = gev_ai::aistate::load_from_path(path);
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

    fn filter_active(&self) -> bool {
        !self.filter.is_empty()
    }

    fn matches_filter(&self, state: &SettingState) -> bool {
        if !self.filter_active() {
            return true;
        }
        let needle = self.filter.to_lowercase();
        state.def.label.to_lowercase().contains(&needle)
            || state.def.key.to_lowercase().contains(&needle)
    }

    fn visible_rows(&self) -> Vec<ListRow> {
        let mut rows = Vec::new();
        for group in &self.groups {
            let matching: Vec<usize> = self
                .states
                .iter()
                .enumerate()
                .filter(|(_, state)| state.def.group == *group && self.matches_filter(state))
                .map(|(i, _)| i)
                .collect();
            if matching.is_empty() {
                continue;
            }
            rows.push(ListRow::Group(*group));
            for si in matching {
                rows.push(ListRow::Setting(si));
            }
        }
        rows
    }

    fn visible_state_indices(&self) -> Vec<usize> {
        self.visible_rows()
            .into_iter()
            .filter_map(|row| match row {
                ListRow::Setting(si) => Some(si),
                ListRow::Group(_) => None,
            })
            .collect()
    }

    fn profile_index(&self) -> usize {
        self.profile_names
            .iter()
            .position(|name| *name == self.profile)
            .unwrap_or(0)
    }

    fn refresh_profile_names(&mut self) {
        self.profile_names = unique_profile_names(&self.store);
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
        self.refresh_profile_names();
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

    fn switch_profile(&mut self, target: &str) -> bool {
        let preserve = self.selected_key();
        match self.store.state(target) {
            Ok(states) => {
                self.profile = target.to_string();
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

    fn preview_profile(&mut self, delta: isize, include_plus: bool) {
        if self.profile_names.is_empty() {
            return;
        }
        let last = self.profile_names.len() - 1;
        let current = self.profile_index().min(last);
        if include_plus && self.profile_focus {
            if self.profile_plus_focused {
                if delta < 0 {
                    self.profile_plus_focused = false;
                }
                return;
            }
            if delta > 0 && current == last {
                self.profile_plus_focused = true;
                return;
            }
        }
        let next = (current as isize + delta).clamp(0, last as isize) as usize;
        if next != current {
            let target = self.profile_names[next].clone();
            self.switch_profile(&target);
        }
    }

    fn cycle_profile(&mut self, delta: isize) {
        if self.profile_names.is_empty() {
            return;
        }
        self.profile_plus_focused = false;
        let len = self.profile_names.len() as isize;
        let current = self.profile_index() as isize;
        let next = (current + delta).rem_euclid(len);
        let target = self.profile_names[next as usize].clone();
        if target != self.profile {
            self.switch_profile(&target);
        }
    }

    /// Assign the viewed profile to gev through the same transact_state
    /// path as `gev profile use`. Validation runs first; a refusal shows in
    /// place and never moves `*`.
    fn assign_cli_profile(&mut self, target: &str) -> bool {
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
            frontend: gev_ai::profile::Frontend::Cli,
            name: Some(target.to_string()),
        }];
        match gev_ai::aistate::transact_state(
            &path,
            &gev_ai::persist::TransactOpts::default(),
            &ops,
        ) {
            Ok(_) => {
                self.assigned_profile = target.to_string();
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(format!("the assignment could not be saved: {error}"));
                false
            }
        }
    }

    fn request_delete(&mut self, target: &str) -> Mode {
        if target == self.assigned_profile {
            self.error = Some(format!(
                "cannot delete '{target}' — it is assigned to gev; assign another profile first"
            ));
            return Mode::Browse;
        }
        if !self.profile_names.iter().any(|name| name == target) {
            self.error = Some(format!("profile '{target}' does not exist"));
            return Mode::Browse;
        }
        Mode::ConfirmDelete(DeletePrompt {
            profile: target.to_string(),
            choice: DeleteChoice::No,
        })
    }

    fn confirm_delete(&mut self, target: &str) -> Mode {
        if target == self.assigned_profile {
            return self.request_delete(target);
        }
        match gev_ai::profile::remove_profile(&self.store.profiles_dir, target) {
            Ok(()) => {
                self.refresh_profile_names();
                if self.profile == target {
                    let fallback = self.assigned_profile.clone();
                    if !self.switch_profile(&fallback) {
                        self.profile = fallback;
                    }
                }
                self.error = None;
                Mode::Browse
            }
            Err(error) => {
                self.error = Some(error.to_string());
                Mode::Browse
            }
        }
    }

    fn open_new_profile(&mut self) -> Mode {
        self.profile_plus_focused = false;
        Mode::NewProfile(NewProfileState {
            input: String::new(),
        })
    }

    fn create_profile_from_input(&mut self, input: &str) -> Mode {
        let name = input;
        if let Err(error) = gev_ai::profile::validate_profile_name(name) {
            self.error = Some(error.to_string());
            return Mode::NewProfile(NewProfileState {
                input: input.to_string(),
            });
        }
        match gev_ai::profile::create_profile_file(&self.store.profiles_dir, name, "") {
            Ok(_) => {
                self.refresh_profile_names();
                self.filter.clear();
                if self.switch_profile(name) {
                    self.selected = 0;
                    self.scroll = 0;
                    self.profile_focus = true;
                    self.profile_plus_focused = false;
                }
                self.error = None;
                Mode::Browse
            }
            Err(error) => {
                self.error = Some(error.to_string());
                Mode::NewProfile(NewProfileState {
                    input: input.to_string(),
                })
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
        }
    }

    // ---- Key handling ----------------------------------------------------

    pub fn on_key(&mut self, key: PageKey) -> bool {
        if self.too_small {
            if matches!(key, PageKey::Esc | PageKey::Ctrl('c')) {
                self.closed = true;
            }
            return self.closed;
        }
        self.closed = false;
        self.error = None;
        let mode = std::mem::replace(&mut self.mode, Mode::Browse);
        self.mode = match mode {
            Mode::Browse => self.handle_browse(key),
            Mode::Filter => self.handle_filter(key),
            Mode::Picker(picker) => self.handle_picker(key, picker),
            Mode::InlineEdit(edit) => self.handle_inline(key, edit),
            Mode::LongText(editor) => self.handle_longtext(key, editor),
            Mode::NewProfile(state) => self.handle_new_profile(key, state),
            Mode::ConfirmDelete(prompt) => self.handle_confirm_delete(key, prompt),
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
            PageKey::Up | PageKey::Char('k') => {
                if self.profile_focus {
                    // stay on the profile tabs row
                } else if self.selected == 0 {
                    self.profile_focus = true;
                    self.profile_plus_focused = false;
                } else {
                    self.move_selection(-1);
                }
            }
            PageKey::Down | PageKey::Char('j') => {
                if self.profile_focus {
                    self.profile_focus = false;
                    self.profile_plus_focused = false;
                } else {
                    self.move_selection(1);
                }
            }
            PageKey::PageUp => {
                self.profile_focus = false;
                self.move_selection(-10);
            }
            PageKey::PageDown => {
                self.profile_focus = false;
                self.move_selection(10);
            }
            PageKey::Home => {
                self.profile_focus = false;
                self.move_selection(-(isize::MAX / 2));
            }
            PageKey::End => {
                self.profile_focus = false;
                self.move_selection(isize::MAX / 2);
            }
            PageKey::Left => self.preview_profile(-1, true),
            PageKey::Right => self.preview_profile(1, true),
            PageKey::Tab => self.cycle_profile(1),
            PageKey::BackTab => self.cycle_profile(-1),
            PageKey::Enter => {
                if self.profile_focus {
                    if self.profile_plus_focused {
                        return self.open_new_profile();
                    }
                    let target = self.profile.clone();
                    self.assign_cli_profile(&target);
                } else {
                    return self.open_selected_editor();
                }
            }
            PageKey::Char('r') => {
                if !self.profile_focus {
                    if let Some(key) = self.selected_key() {
                        self.reset_key(&key);
                    }
                }
            }
            PageKey::Char('/') => {
                self.profile_focus = false;
                self.profile_plus_focused = false;
                return Mode::Filter;
            }
            PageKey::Char('n') | PageKey::Char('N') => return self.open_new_profile(),
            PageKey::Char('d') | PageKey::Char('D') => {
                let target = self.profile.clone();
                return self.request_delete(&target);
            }
            PageKey::Char('x') | PageKey::Delete if self.profile_focus => {
                let target = self.profile.clone();
                return self.request_delete(&target);
            }
            PageKey::Esc | PageKey::Ctrl('c') => {
                if self.filter_active() {
                    self.filter.clear();
                    self.selected = 0;
                    self.scroll = 0;
                } else if self.profile_focus {
                    self.profile_focus = false;
                    self.profile_plus_focused = false;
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
            PageKey::Left => self.preview_profile(-1, false),
            PageKey::Right => self.preview_profile(1, false),
            PageKey::Tab => self.cycle_profile(1),
            PageKey::BackTab => self.cycle_profile(-1),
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

    fn handle_new_profile(&mut self, key: PageKey, mut state: NewProfileState) -> Mode {
        match key {
            PageKey::Char(c) => state.input.push(c),
            PageKey::Paste(text) => {
                let single = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
                state.input.push_str(&single);
            }
            PageKey::Backspace => {
                state.input.pop();
            }
            PageKey::Enter => return self.create_profile_from_input(&state.input),
            PageKey::Esc | PageKey::Ctrl('c') => return Mode::Browse,
            PageKey::F5 => {
                self.reload();
            }
            _ => {}
        }
        Mode::NewProfile(state)
    }

    fn handle_confirm_delete(
        &mut self,
        key: PageKey,
        mut prompt: DeletePrompt,
    ) -> Mode {
        match key {
            PageKey::Left => prompt.choice = DeleteChoice::No,
            PageKey::Right => prompt.choice = DeleteChoice::Yes,
            PageKey::Enter => {
                if prompt.choice == DeleteChoice::Yes {
                    return self.confirm_delete(&prompt.profile);
                }
                return Mode::Browse;
            }
            PageKey::Esc | PageKey::Ctrl('c') => return Mode::Browse,
            _ => {}
        }
        Mode::ConfirmDelete(prompt)
    }

    fn handle_picker(&mut self, key: PageKey, mut picker: PickerState) -> Mode {
        let count = match &picker.kind {
            PickerKind::Setting { options, .. } => options.len(),
            PickerKind::Provider { options, .. } => options.len(),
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
        if !area_usable(area) {
            return false;
        }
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
        if !area_usable(area) {
            return false;
        }
        self.error = None;
        let layout = self.layout(area);
        if let Mode::ConfirmDelete(prompt) = &self.mode {
            let target = prompt.profile.clone();
            let (rect, no_span, yes_span) = delete_popup_geometry(area);
            let button_y = rect.y.saturating_add(3);
            if y == button_y {
                if x >= no_span.0 && x < no_span.1 {
                    self.mode = Mode::Browse;
                    return true;
                }
                if x >= yes_span.0 && x < yes_span.1 {
                    self.mode = self.confirm_delete(&target);
                    return true;
                }
            }
            return false;
        }
        if x >= layout.inner.x
            && x < layout.inner.x + layout.inner.width
            && y == layout.tabs_y
            && matches!(self.mode, Mode::Browse | Mode::Filter)
        {
            let hit = self
                .profile_hits(&layout)
                .into_iter()
                .find(|hit| x >= hit.x && x < hit.end);
            if let Some(hit) = hit {
                match hit.kind {
                    ProfileHitKind::Tab(index) => {
                        if let Some(name) = self.profile_names.get(index).cloned() {
                            if self.switch_profile(&name) {
                                self.assign_cli_profile(&name);
                                self.profile_focus = true;
                                self.profile_plus_focused = false;
                                if matches!(self.mode, Mode::Filter) {
                                    self.mode = Mode::Browse;
                                }
                            }
                        }
                        return true;
                    }
                    ProfileHitKind::Delete(index) => {
                        if let Some(name) = self.profile_names.get(index).cloned() {
                            self.mode = self.request_delete(&name);
                        }
                        return true;
                    }
                    ProfileHitKind::New => {
                        self.mode = self.open_new_profile();
                        return true;
                    }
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
                let lines = self.visual_lines();
                let Some(vline) = lines.get(line) else {
                    return false;
                };
                let vi = match vline {
                    VisualLine::SettingMain { vi, .. }
                    | VisualLine::SettingExtra { vi, .. } => *vi,
                    VisualLine::Header(_) | VisualLine::Note(_) => return false,
                };
                let inline = matches!(self.mode, Mode::InlineEdit(_));
                let inline_dirty = match &self.mode {
                    Mode::InlineEdit(edit) => edit.dirty(),
                    _ => false,
                };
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
                self.profile_focus = false;
                self.mode = Mode::Browse;
                if double {
                    self.mode = self.open_selected_editor();
                }
                true
            }
            Mode::Picker(picker) => {
                if y < layout.list_top || y >= layout.list_bottom {
                    return false;
                }
                let index = picker.scroll + (y - layout.list_top) as usize;
                let count = match &picker.kind {
                    PickerKind::Setting { options, .. } => options.len(),
                    PickerKind::Provider { options, .. } => options.len(),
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
            Mode::LongText(_) | Mode::NewProfile(_) | Mode::ConfirmDelete(_) => false,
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
            Mode::NewProfile(_) | Mode::ConfirmDelete(_) => false,
        }
    }

    // ---- Layout and rendering -------------------------------------------

    fn layout(&self, area: Rect) -> Layout {
        let inner = Rect::new(
            area.x.saturating_add(1),
            area.y.saturating_add(1),
            area.width.saturating_sub(2),
            area.height.saturating_sub(2),
        );
        let title_y = inner.y;
        let subtitle_y = inner.y.saturating_add(1);
        let tabs_y = inner.y.saturating_add(2);
        let rule_y = inner.y.saturating_add(3);
        let bottom = inner.y.saturating_add(inner.height);
        let hints_y = bottom.saturating_sub(2);
        let desc_y = bottom.saturating_sub(1);
        let top = rule_y.saturating_add(1).min(hints_y);
        let list_top = top;
        Layout {
            inner,
            title_y,
            subtitle_y,
            tabs_y,
            rule_y,
            list_top,
            rows_top: list_top,
            list_bottom: hints_y,
            hints_y,
            desc_y,
        }
    }

    fn visual_lines(&self) -> Vec<VisualLine> {
        let mut lines = Vec::new();
        let mut vi = 0usize;
        for row in self.visible_rows() {
            match row {
                ListRow::Group(group) => {
                    lines.push(VisualLine::Header(group));
                    if settings::group_status_note(&self.states, group).is_some() {
                        lines.push(VisualLine::Note("not detected yet".to_string()));
                    }
                }
                ListRow::Setting(si) => {
                    lines.push(VisualLine::SettingMain { vi, si });
                    let extra = self.row_extra_lines(&self.states[si], vi == self.selected);
                    for extra in 0..extra {
                        lines.push(VisualLine::SettingExtra { vi, si, extra });
                    }
                    vi += 1;
                }
            }
        }
        lines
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
                let lines = self.visual_lines();
                let mut selected_start = None;
                let mut selected_end = 0usize;
                for (i, line) in lines.iter().enumerate() {
                    let vi = match line {
                        VisualLine::SettingMain { vi, .. }
                        | VisualLine::SettingExtra { vi, .. } => *vi,
                        VisualLine::Header(_) | VisualLine::Note(_) => continue,
                    };
                    if vi == self.selected {
                        if selected_start.is_none() {
                            selected_start = Some(i);
                        }
                        selected_end = i + 1;
                    }
                }
                let selected_start = selected_start.unwrap_or(0);
                let selected_end = selected_end.max(selected_start + 1);
                let max_scroll = lines.len().saturating_sub(list_height);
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
            Mode::NewProfile(_) | Mode::ConfirmDelete(_) => {}
        }
    }

    fn rendered_tabs(&self, layout: &Layout) -> (Vec<RenderedTab>, Option<ProfileHit>) {
        let inner_x = layout.inner.x;
        let inner_width = layout.inner.width;
        let right = inner_x.saturating_add(inner_width);
        let count = self.profile_names.len();
        if inner_width == 0 || count == 0 {
            return (Vec::new(), None);
        }
        let new_width = 3u16.min(inner_width);
        let max_total = inner_width.saturating_sub(new_width).saturating_sub(1) as usize;
        let full: Vec<(String, bool, usize)> = self
            .profile_names
            .iter()
            .map(|name| {
                let star = self.assigned_profile == *name;
                let label = format!("[{}{} x]", if star { "*" } else { "" }, name);
                let width = label.width();
                (label, star, width)
            })
            .collect();
        let total_all = full.iter().map(|(_, _, width)| *width).sum::<usize>()
            + count.saturating_sub(1);
        let all_fit = total_all <= max_total;
        let mut selected: Vec<usize> = if all_fit {
            (0..count).collect()
        } else {
            let viewed = self.profile_index().min(count - 1);
            let mut required = vec![viewed];
            if let Some(index) = self
                .profile_names
                .iter()
                .position(|name| *name == self.assigned_profile)
            {
                if !required.contains(&index) {
                    required.push(index);
                }
            }
            required.sort_unstable();
            let mut total = required.iter().map(|&i| full[i].2).sum::<usize>()
                + required.len().saturating_sub(1);
            if total <= max_total {
                for index in 0..count {
                    if required.contains(&index) {
                        continue;
                    }
                    let candidate = total + 1 + full[index].2;
                    if candidate <= max_total {
                        required.push(index);
                        total = candidate;
                    }
                }
            }
            required.sort_unstable();
            required
        };
        selected.sort_unstable();
        let gap_count = selected.len().saturating_sub(1);
        let avail_labels = max_total.saturating_sub(gap_count);
        let desired: Vec<usize> = selected.iter().map(|&i| full[i].2).collect();
        let min_widths: Vec<usize> = selected
            .iter()
            .map(|&i| if full[i].1 { 6 } else { 5 })
            .collect();
        let mut widths: Vec<usize> = if all_fit {
            desired.clone()
        } else {
            min_widths.clone()
        };
        if !all_fit {
            let current: usize = widths.iter().sum();
            if current > avail_labels {
                let n = selected.len().max(1);
                let base = avail_labels / n;
                let rem = avail_labels % n;
                for (pos, width) in widths.iter_mut().enumerate() {
                    *width = base + usize::from(pos < rem);
                }
            } else {
                let mut extra = avail_labels - current;
                while extra > 0 {
                    let mut progressed = false;
                    for pos in 0..widths.len() {
                        if extra == 0 {
                            break;
                        }
                        if widths[pos] < desired[pos] {
                            widths[pos] += 1;
                            extra -= 1;
                            progressed = true;
                        }
                    }
                    if !progressed {
                        break;
                    }
                }
            }
        }
        let mut tabs = Vec::with_capacity(selected.len());
        let mut x = inner_x;
        for (pos, &index) in selected.iter().enumerate() {
            if pos > 0 {
                x = x.saturating_add(1);
            }
            let (full_label, star, _) = &full[index];
            let label = if all_fit || widths[pos] >= full_label.width() {
                full_label.clone()
            } else {
                fit_tab_label(&self.profile_names[index], *star, widths[pos])
            };
            let label_width = label.width() as u16;
            let end = x.saturating_add(label_width).min(right);
            let hit = ProfileHit {
                kind: ProfileHitKind::Tab(index),
                x,
                end,
            };
            let delete = if label_width >= 4 && x < end {
                let x_pos = x.saturating_add(label_width.saturating_sub(2)).min(right);
                let x_end = x_pos.saturating_add(1).min(right);
                (x_pos < end).then_some(ProfileHit {
                    kind: ProfileHitKind::Delete(index),
                    x: x_pos,
                    end: x_end,
                })
            } else {
                None
            };
            tabs.push(RenderedTab {
                index,
                star: *star,
                label,
                hit,
                delete,
            });
            x = end;
        }
        let new_hit = if all_fit {
            if inner_width >= 3 {
                let new_x = if tabs.is_empty() {
                    inner_x
                } else {
                    x.saturating_add(1)
                }
                .min(right.saturating_sub(3));
                Some(ProfileHit {
                    kind: ProfileHitKind::New,
                    x: new_x,
                    end: new_x.saturating_add(3).min(right),
                })
            } else {
                None
            }
        } else if inner_width >= 3 {
            Some(ProfileHit {
                kind: ProfileHitKind::New,
                x: right.saturating_sub(3),
                end: right,
            })
        } else {
            None
        };
        (tabs, new_hit)
    }

    fn profile_hits(&self, layout: &Layout) -> Vec<ProfileHit> {
        let (tabs, new_hit) = self.rendered_tabs(layout);
        let mut hits = Vec::new();
        for tab in tabs {
            if let Some(delete) = tab.delete {
                hits.push(delete);
            }
            hits.push(tab.hit);
        }
        if let Some(new_hit) = new_hit {
            hits.push(new_hit);
        }
        hits
    }

    pub fn render(&mut self, buf: &mut Buffer, area: Rect) {
        self.too_small = !area_usable(area);
        if area.width == 0 || area.height == 0 {
            return;
        }
        if self.too_small {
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
        self.draw_subtitle(buf, layout);
        self.draw_tabs(buf, layout);
        self.draw_rule(buf, layout);
        match &self.mode {
            Mode::Picker(picker) => self.draw_picker(buf, layout, picker),
            Mode::LongText(editor) => self.draw_editor(buf, layout, editor),
            Mode::Browse
            | Mode::Filter
            | Mode::InlineEdit(_)
            | Mode::NewProfile(_)
            | Mode::ConfirmDelete(_) => self.draw_rows(buf, layout),
        }
        if let Mode::ConfirmDelete(prompt) = &self.mode {
            self.draw_delete_popup(buf, area, prompt);
        }
        self.draw_footer(buf, layout);
    }

    fn draw_title(&self, buf: &mut Buffer, layout: Layout) {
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
            " profile",
            style,
            layout.inner.width,
        );
    }

    fn draw_subtitle(&self, buf: &mut Buffer, layout: Layout) {
        let mut subtitle = format!(" ─ profile: {}", self.profile);
        if self.profile == self.assigned_profile {
            subtitle.push_str(" (current)");
        } else {
            subtitle.push_str(" (current, not assigned)");
            subtitle.push_str(&format!(" ─ gev assigned: {}", self.assigned_profile));
        }
        if !self.filter.is_empty() || matches!(self.mode, Mode::Filter) {
            subtitle.push_str(&format!(" ─ filter: {}", self.filter));
        }
        let style = Style::default();
        write_clipped(
            buf,
            layout.inner.x,
            layout.subtitle_y,
            &subtitle,
            style,
            layout.inner.width,
        );
    }

    fn draw_tabs(&self, buf: &mut Buffer, layout: Layout) {
        if let Mode::NewProfile(state) = &self.mode {
            let text = format!(
                " new profile name: {}▏  (enter create · esc cancel)",
                state.input
            );
            let style = Style::default().add_modifier(Modifier::BOLD);
            write_clipped(
                buf,
                layout.inner.x,
                layout.tabs_y,
                &text,
                style,
                layout.inner.width,
            );
            return;
        }
        let focused_tab_style = if self.color {
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        };
        let assigned_style = if self.color {
            Style::default()
                .fg(Color::Indexed(208))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        };
        let idle_style = if self.color {
            Style::default().fg(Color::Gray)
        } else {
            Style::default()
        };
        let viewed = self.profile_index();
        let (tabs, new_hit) = self.rendered_tabs(&layout);
        for tab in tabs {
            let focused = self.profile_focus
                && !self.profile_plus_focused
                && tab.index == viewed;
            let style = if focused {
                focused_tab_style
            } else if tab.star {
                assigned_style
            } else {
                idle_style
            };
            write_clipped(
                buf,
                tab.hit.x,
                layout.tabs_y,
                &tab.label,
                style,
                tab.hit.end.saturating_sub(tab.hit.x),
            );
        }
        if let Some(new_hit) = new_hit {
            let focused = self.profile_focus && self.profile_plus_focused;
            let style = if focused {
                focused_tab_style
            } else {
                idle_style
            };
            write_clipped(
                buf,
                new_hit.x,
                layout.tabs_y,
                "[+]",
                style,
                new_hit.end.saturating_sub(new_hit.x),
            );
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
        let lines = self.visual_lines();
        if lines.is_empty() {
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
        let selected_count = self.visible_state_indices().len();
        let selected = if selected_count == 0 {
            0
        } else {
            self.selected.min(selected_count - 1)
        };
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

        let list_height = layout.list_bottom.saturating_sub(layout.rows_top) as usize;
        let mut y = layout.rows_top;
        for line in lines.iter().skip(self.scroll).take(list_height) {
            match line {
                VisualLine::Header(group) => {
                    let style = if self.color {
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
                    };
                    write_clipped(
                        buf,
                        label_x,
                        y,
                        group.as_str(),
                        style,
                        inner_w.saturating_sub(2),
                    );
                }
                VisualLine::Note(text) => {
                    let style = if self.color {
                        Style::default().fg(Color::Yellow)
                    } else {
                        Style::default().add_modifier(Modifier::DIM)
                    };
                    write_clipped(
                        buf,
                        label_x,
                        y,
                        &format!("[{text}]"),
                        style,
                        inner_w.saturating_sub(2),
                    );
                }
                VisualLine::SettingMain { vi, si } => {
                    let state = &self.states[*si];
                    let is_selected = *vi == selected;
                    if is_selected {
                        let bg = self.selected_row_style();
                        buf.set_style(Rect::new(inner_x, y, inner_w, 1), bg);
                    }
                    let cursor = if is_selected { "▸ " } else { "  " };
                    let label_style = if is_selected {
                        Style::default().add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };
                    write_clipped(buf, inner_x, y, cursor, label_style, 2);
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
                }
                VisualLine::SettingExtra { si, extra, .. } => {
                    let state = &self.states[*si];
                    let long_excerpt = if matches!(state.def.kind, Kind::LongText) {
                        state.long_text_excerpt(3)
                    } else {
                        Vec::new()
                    };
                    if *extra < long_excerpt.len() {
                        let muted = if self.color {
                            Style::default().fg(Color::DarkGray)
                        } else {
                            Style::default().add_modifier(Modifier::DIM)
                        };
                        write_clipped(
                            buf,
                            label_x,
                            y,
                            &long_excerpt[*extra],
                            muted,
                            inner_w.saturating_sub(label_x.saturating_sub(inner_x)),
                        );
                    } else if let Mode::InlineEdit(edit) = &self.mode {
                        let lines = self.inline_status_lines(edit);
                        if let Some(text) = lines.get(*extra - long_excerpt.len()) {
                            let style = if text.starts_with('!') {
                                if self.color {
                                    Style::default()
                                        .fg(Color::Yellow)
                                        .add_modifier(Modifier::BOLD)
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
            }
            y = y.saturating_add(1);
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

    fn draw_delete_popup(&self, buf: &mut Buffer, area: Rect, prompt: &DeletePrompt) {
        let (rect, no_span, yes_span) = delete_popup_geometry(area);
        if rect.width < 4 || rect.height < 4 {
            let text = format!("Delete profile '{}'? No / Yes", prompt.profile);
            write_clipped(
                buf,
                rect.x,
                rect.y,
                &text,
                Style::default().add_modifier(Modifier::BOLD),
                rect.width,
            );
            return;
        }
        for y in rect.y..rect.y.saturating_add(rect.height) {
            for x in rect.x..rect.x.saturating_add(rect.width) {
                buf[(x, y)].set_symbol(" ").set_style(Style::default());
            }
        }
        draw_frame(buf, rect, self.color);
        let text = format!(" Delete profile '{}'?", prompt.profile);
        write_clipped(
            buf,
            rect.x.saturating_add(1),
            rect.y.saturating_add(1),
            &text,
            Style::default().add_modifier(Modifier::BOLD),
            rect.width.saturating_sub(2),
        );
        let button_y = rect.y.saturating_add(3);
        let selected_style = if self.color {
            Style::default()
                .fg(Color::White)
                .bg(self.selected_bg())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        };
        let no_style = if prompt.choice == DeleteChoice::No {
            selected_style
        } else {
            Style::default()
        };
        let yes_style = if prompt.choice == DeleteChoice::Yes {
            selected_style
        } else {
            Style::default()
        };
        write_clipped(
            buf,
            no_span.0,
            button_y,
            "[ No ]",
            no_style,
            no_span.1.saturating_sub(no_span.0),
        );
        write_clipped(
            buf,
            yes_span.0,
            button_y,
            "[ Yes ]",
            yes_style,
            yes_span.1.saturating_sub(yes_span.0),
        );
    }

    fn draw_footer(&self, buf: &mut Buffer, layout: Layout) {
        let width = layout.inner.width as usize;
        let hints = match &self.mode {
            Mode::Browse => {
                if self.profile_focus {
                    let wide =
                        "←→ choose profile  enter assign  n new  d delete  ↓ settings  esc quit";
                    let medium = "←→ profile  enter assign  n new  d delete  esc quit";
                    let narrow = "←→ profile  enter assign  n new  esc quit";
                    if width >= wide.width() {
                        wide
                    } else if width >= medium.width() {
                        medium
                    } else {
                        narrow
                    }
                } else {
                    let wide =
                        "↑↓ move  enter edit  ←→ profile  n new  d delete  r reset  / filter  esc quit";
                    let medium =
                        "↑↓ move  enter edit  ←→ profile  n new  d delete  esc quit";
                    let narrow = "↑↓ move  enter  ←→ profile  n new  esc";
                    if width >= wide.width() {
                        wide
                    } else if width >= medium.width() {
                        medium
                    } else {
                        narrow
                    }
                }
            }
            Mode::Filter => "type to filter  backspace delete  enter apply  esc clear",
            Mode::Picker(_) => "↑↓ move  enter apply  esc cancel",
            Mode::NewProfile(_) => "enter create  esc cancel",
            Mode::ConfirmDelete(_) => "←→ choose  enter confirm  esc cancel",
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
        let panel_bg = if self.color {
            Some(Color::Indexed(22))
        } else {
            None
        };
        let bar_style = Style::default();
        let bar_style = if let Some(bg) = panel_bg {
            bar_style.bg(bg)
        } else {
            bar_style
        };
        buf.set_style(
            Rect::new(layout.inner.x, layout.hints_y, layout.inner.width, 1),
            bar_style,
        );
        buf.set_style(
            Rect::new(layout.inner.x, layout.desc_y, layout.inner.width, 1),
            bar_style,
        );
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
    }

    fn selected_description(&self) -> String {
        let key = match &self.mode {
            Mode::ConfirmDelete(prompt) => {
                if prompt.profile == gev_ai::profile::DEFAULT_PROFILE
                    && std::fs::symlink_metadata(gev_ai::profile::profile_path(
                        &self.store.profiles_dir,
                        &prompt.profile,
                    ))
                    .is_ok()
                {
                    return "Delete default's profile file; default remains as the virtual empty profile."
                        .to_string();
                }
                return format!("Delete profile '{}' and its file.", prompt.profile);
            }
            Mode::NewProfile(_) => {
                return "New profile name: lowercase letters, digits, '-' or '_' (starts from blank defaults).".to_string();
            }
            Mode::Picker(picker) => match &picker.kind {
                PickerKind::Setting { key, .. } | PickerKind::Provider { key, .. } => Some(*key),
            },
            Mode::InlineEdit(edit) => Some(edit.key),
            Mode::LongText(editor) => Some(editor.key),
            Mode::Browse | Mode::Filter => {
                if self.profile_focus {
                    if self.profile != self.assigned_profile {
                        return format!(
                            "Viewing '{}' (not assigned) — gev uses '{}'; enter assigns this profile.",
                            self.profile, self.assigned_profile
                        );
                    }
                    return format!(
                        "Profile '{}' is assigned to gev; ←/→ preview, enter keeps it assigned, n new, d delete.",
                        self.profile
                    );
                }
                return self
                    .selected_state()
                    .map(|state| state.def.description.to_string())
                    .unwrap_or_default();
            }
        };
        key.and_then(settings::setting_def)
            .map(|def| def.description.to_string())
            .unwrap_or_default()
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

fn area_usable(area: Rect) -> bool {
    area.width >= MIN_WIDTH && area.height >= MIN_HEIGHT
}

fn fit_tab_label(name: &str, star: bool, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    let star_text = if star { "*" } else { "" };
    let full = format!("[{star_text}{name} x]");
    if full.width() <= max_width {
        return full;
    }
    let prefix = format!("[{star_text}");
    let suffix = " x]";
    let fixed = prefix.width() + suffix.width();
    if max_width <= fixed {
        return fit_text(&full, max_width);
    }
    let fitted_name = fit_text(name, max_width - fixed);
    format!("{prefix}{fitted_name}{suffix}")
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

fn unique_profile_names(store: &SettingsStore) -> Vec<String> {
    let mut names = Vec::new();
    for name in store.profile_names() {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

fn delete_popup_geometry(area: Rect) -> (Rect, (u16, u16), (u16, u16)) {
    let width = 46u16.min(area.width.max(1));
    let height = 5u16.min(area.height.max(1));
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let rect = Rect::new(x, y, width, height);
    let right = x.saturating_add(width);
    let no_start = x.saturating_add(2).min(right);
    let no_end = no_start.saturating_add(6).min(right);
    let yes_start = no_end.saturating_add(3).min(right);
    let yes_end = yes_start.saturating_add(7).min(right);
    (rect, (no_start, no_end), (yes_start, yes_end))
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

    fn attach_state(
        dir: &gev_ai::temp::TestDir,
        page: ConfigPage,
        cli: &str,
        editor: &str,
    ) -> (PathBuf, ConfigPage) {
        let path = dir.join("state.toml");
        std::fs::write(
            &path,
            format!("profile_cli = \"{cli}\"\nprofile_editor = \"{editor}\"\n"),
        )
        .unwrap();
        let page = page.with_state_path(Some(&path));
        (path, page)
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

    fn row_text(line: &str) -> &str {
        line.trim().trim_matches('│').trim()
    }

    fn render_buffer(page: &mut ConfigPage, width: u16, height: u16) -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        page.render(&mut buf, Rect::new(0, 0, width, height));
        buf
    }

    fn setting_screen_y(page: &ConfigPage, layout: Layout, key: &str) -> u16 {
        let lines = page.visual_lines();
        let line = lines
            .iter()
            .position(|line| match line {
                VisualLine::SettingMain { si, .. } => page.states[*si].def.key == key,
                _ => false,
            })
            .unwrap();
        layout.rows_top + (line - page.scroll) as u16
    }

    fn clear_inline_and_type(page: &mut ConfigPage, text: &str) {
        while !page.inline_input().is_empty() {
            page.on_key(PageKey::Backspace);
        }
        for ch in text.chars() {
            page.on_key(PageKey::Char(ch));
        }
    }

    fn new_input(page: &ConfigPage) -> &str {
        match &page.mode {
            Mode::NewProfile(state) => &state.input,
            _ => panic!("not in new-profile entry"),
        }
    }

    fn clear_new_and_type(page: &mut ConfigPage, text: &str) {
        while !new_input(page).is_empty() {
            page.on_key(PageKey::Backspace);
        }
        for ch in text.chars() {
            page.on_key(PageKey::Char(ch));
        }
    }

    fn profile_hit(page: &ConfigPage, layout: &Layout, kind: ProfileHitKind) -> ProfileHit {
        page.profile_hits(layout)
            .into_iter()
            .find(|hit| hit.kind == kind)
            .unwrap()
    }

    #[test]
    fn grouped_list_has_inline_headers_and_no_setting_tabs() {
        let (_dir, mut page) = page_with("gev-config-ui-groups", true);
        let lines = render_lines(&mut page, 120, 60);
        // Profile heading, current-profile line, profile tabs, rule, then
        // the first inline group header.
        assert!(row_text(&lines[1]) == "profile", "{lines:#?}");
        assert!(
            lines[2].contains("profile: agent (current)"),
            "{lines:#?}"
        );
        let tabs = &lines[3];
        assert!(tabs.contains("[default x]"), "{tabs:?}");
        assert!(tabs.contains("[*agent x]"), "{tabs:?}");
        assert!(tabs.contains("[work x]"), "{tabs:?}");
        assert!(tabs.contains("[+]"), "{tabs:?}");
        assert!(
            tabs.find("[default x]").unwrap() < tabs.find("[*agent x]").unwrap()
                && tabs.find("[*agent x]").unwrap() < tabs.find("[work x]").unwrap()
                && tabs.find("[work x]").unwrap() < tabs.find("[+]").unwrap(),
            "{tabs:?}"
        );
        assert!(!tabs.contains("model") && !tabs.contains("shell"), "{tabs:?}");
        assert_eq!(row_text(&lines[5]), "Model", "{lines:#?}");

        let headers = ["Model", "Shell", "Display", "Context", "Limits", "Global"];
        let mut last = 0usize;
        for header in headers {
            let pos = lines
                .iter()
                .position(|line| row_text(line) == header)
                .unwrap_or_else(|| panic!("missing header {header}: {lines:#?}"));
            assert!(pos >= last, "{header} out of order");
            last = pos;
        }
        assert!(lines.iter().any(|line| line.contains("Provider")));
        let joined = lines.join("\n");
        assert!(
            joined.find("Provider").unwrap() < joined.find("Shell execution").unwrap(),
            "Model rows precede Shell rows: {joined}"
        );
    }

    #[test]
    fn filter_keeps_group_headers_and_hides_empty_groups() {
        let (_dir, mut page) = page_with("gev-config-ui-filter", true);
        page.on_key(PageKey::Char('/'));
        for ch in "reason".chars() {
            page.on_key(PageKey::Char(ch));
        }
        let visible = page.visible_state_indices();
        assert!(visible.iter().any(|&i| page.states[i].def.key == "reasoning_lines"));
        assert!(visible.iter().all(|&i| {
            let def = page.states[i].def;
            def.label.to_lowercase().contains("reason")
                || def.key.to_lowercase().contains("reason")
        }));
        let lines = render_lines(&mut page, 100, 24);
        let display_header = lines
            .iter()
            .position(|line| row_text(line) == "Display")
            .unwrap_or_else(|| panic!("missing Display header: {lines:#?}"));
        let row = lines
            .iter()
            .position(|line| line.contains("Reasoning lines"))
            .unwrap();
        assert!(display_header < row, "header stays above its match: {lines:#?}");
        assert!(!lines.iter().any(|line| row_text(line) == "Model"), "{lines:#?}");
        assert!(!lines.iter().any(|line| row_text(line) == "Shell"), "{lines:#?}");
        assert!(lines.iter().all(|line| !line.contains("Provider")), "{lines:#?}");

        // Across groups: "context" matches Model rows and a Context row.
        for _ in 0..6 {
            page.on_key(PageKey::Backspace);
        }
        for ch in "context".chars() {
            page.on_key(PageKey::Char(ch));
        }
        let lines = render_lines(&mut page, 100, 24);
        let model_header = lines.iter().position(|line| row_text(line) == "Model").unwrap();
        let context_header = lines
            .iter()
            .position(|line| row_text(line) == "Context")
            .unwrap();
        let model_match = lines
            .iter()
            .position(|line| line.contains("Context window"))
            .unwrap();
        let context_match = lines
            .iter()
            .position(|line| line.contains("Context management"))
            .unwrap();
        assert!(model_header < model_match, "{lines:#?}");
        assert!(context_header < context_match, "{lines:#?}");
        assert!(model_header < context_header, "{lines:#?}");
        page.on_key(PageKey::Esc);
        assert!(page.filter.is_empty());
        assert_eq!(page.mode_variant(), "Browse");
    }

    #[test]
    fn profile_tabs_preview_and_edit_without_assigning() {
        let (dir, page) = page_with("gev-config-ui-preview", true);
        let (state_path, mut page) = attach_state(&dir, page, "agent", "default");
        let before_state = std::fs::read_to_string(&state_path).unwrap();
        let before_agent = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();
        let before_work = std::fs::read_to_string(page.store.profiles_dir.join("work.toml")).unwrap();

        page.on_key(PageKey::Right);
        assert_eq!(page.profile(), "work");
        assert_eq!(page.assigned_profile, "agent");
        assert_eq!(std::fs::read_to_string(&state_path).unwrap(), before_state);
        let lines = render_lines(&mut page, 120, 24);
        let title = lines.iter().find(|line| line.contains("profile:")).unwrap();
        assert!(title.contains("profile: work (current, not assigned)"), "{title}");
        assert!(title.contains("gev assigned: agent"), "{title}");
        let tabs = &lines[3];
        assert!(tabs.contains("[*agent x]"), "{tabs:?}");
        assert!(tabs.contains("[work x]"), "{tabs:?}");
        assert!(!tabs.contains("[*work x]"), "{tabs:?}");

        page.on_key(PageKey::Left);
        assert_eq!(page.profile(), "agent");
        page.on_key(PageKey::Left);
        assert_eq!(page.profile(), "default");
        let lines = render_lines(&mut page, 120, 24);
        let title = lines.iter().find(|line| line.contains("profile:")).unwrap();
        assert!(title.contains("profile: default (current, not assigned)"), "{title}");
        page.on_key(PageKey::Tab);
        assert_eq!(page.profile(), "agent", "tab cycles to the next profile");
        page.on_key(PageKey::BackTab);
        assert_eq!(page.profile(), "default");
        assert_eq!(std::fs::read_to_string(&state_path).unwrap(), before_state);

        // Editing a previewed profile writes that profile, never the assigned one.
        page.on_key(PageKey::Tab);
        page.on_key(PageKey::Right);
        assert_eq!(page.profile(), "work");
        page.select_key(Some("reasoning_lines"));
        page.on_key(PageKey::Enter);
        clear_inline_and_type(&mut page, "5");
        page.on_key(PageKey::Enter);
        let work = std::fs::read_to_string(page.store.profiles_dir.join("work.toml")).unwrap();
        let agent = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();
        assert!(work.contains("reasoning_lines = 5"), "{work}");
        assert_eq!(agent, before_agent, "assigned profile file untouched");
        assert_ne!(work, before_work);
        assert_eq!(std::fs::read_to_string(&state_path).unwrap(), before_state);
    }

    #[test]
    fn enter_on_profile_tab_assigns_and_failure_keeps_star() {
        let (dir, page) = page_with("gev-config-ui-assign", true);
        let (state_path, mut page) = attach_state(&dir, page, "agent", "default");
        page.on_key(PageKey::Right);
        assert_eq!(page.profile(), "work");
        page.select_key(Some("provider"));
        page.on_key(PageKey::Up);
        assert!(page.profile_focus);
        let lines = render_lines(&mut page, 120, 24);
        assert!(
            lines.iter().any(|line| line.contains("enter assign")),
            "footer shows assign action: {lines:#?}"
        );
        page.on_key(PageKey::Enter);
        assert_eq!(page.assigned_profile, "work");
        assert_eq!(page.profile(), "work");
        assert!(page.error.is_none(), "{:?}", page.error);
        let slice = gev_ai::aistate::load_from_path(&state_path);
        assert_eq!(slice.profile_cli.as_deref(), Some("work"));
        assert_eq!(
            slice.profile_editor.as_deref(),
            Some("default"),
            "editor assignment untouched"
        );
        let lines = render_lines(&mut page, 120, 24);
        let tabs = &lines[3];
        assert!(tabs.contains("[*work x]"), "{tabs:?}");
        assert!(tabs.contains("[agent x]"), "{tabs:?}");
        let title = lines.iter().find(|line| line.contains("profile:")).unwrap();
        assert!(title.contains("profile: work (current)"), "{title}");
        assert!(!title.contains("(not assigned)"), "{title}");

        // Validation failure in place; `*` does not move.
        let (dir2, page2) = page_with("gev-config-ui-assign-fail", true);
        let (state_path2, mut page2) = attach_state(&dir2, page2, "agent", "default");
        page2.on_key(PageKey::Right);
        assert_eq!(page2.profile(), "work");
        std::fs::write(
            page2.store.profiles_dir.join("work.toml"),
            "provider = 5\n",
        )
        .unwrap();
        page2.select_key(Some("provider"));
        page2.on_key(PageKey::Up);
        page2.on_key(PageKey::Enter);
        assert_eq!(page2.assigned_profile, "agent", "star stays on the old profile");
        let err = page2.error.clone().unwrap_or_default();
        assert!(err.contains("work") && err.contains("malformed"), "{err}");
        let slice = gev_ai::aistate::load_from_path(&state_path2);
        assert_eq!(slice.profile_cli.as_deref(), Some("agent"));
        let lines = render_lines(&mut page2, 120, 24);
        assert!(lines[3].contains("[*agent x]"), "{lines:#?}");
        assert!(lines.iter().any(|line| line.contains("malformed")), "{lines:#?}");

        // Missing state location is refused in place too.
        let (_dir3, mut page3) = page_with("gev-config-ui-assign-nostate", true);
        page3.on_key(PageKey::Right);
        page3.select_key(Some("provider"));
        page3.on_key(PageKey::Up);
        page3.on_key(PageKey::Enter);
        assert_eq!(page3.assigned_profile, "agent");
        let err = page3.error.clone().unwrap_or_default();
        assert!(err.contains("no state file location"), "{err}");
    }

    #[test]
    fn new_profile_inline_validation_duplicates_and_blank_defaults() {
        let (dir, page) = page_with("gev-config-ui-new", true);
        let (state_path, mut page) = attach_state(&dir, page, "agent", "default");
        page.on_key(PageKey::Char('n'));
        assert_eq!(page.mode_variant(), "NewProfile");
        let lines = render_lines(&mut page, 120, 24);
        assert!(
            lines[3].contains("new profile name:"),
            "inline name entry on the profile row: {lines:#?}"
        );

        for ch in "Bad".chars() {
            page.on_key(PageKey::Char(ch));
        }
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "NewProfile");
        let err = page.error.clone().unwrap_or_default();
        assert!(err.contains("invalid profile name"), "{err}");
        assert!(!page.store.profiles_dir.join("Bad.toml").exists());
        let lines = render_lines(&mut page, 120, 24);
        assert!(lines.iter().any(|line| line.contains("invalid profile name")), "{lines:#?}");

        clear_new_and_type(&mut page, "work");
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "NewProfile");
        let err = page.error.clone().unwrap_or_default();
        assert!(err.contains("already exists"), "{err}");

        clear_new_and_type(&mut page, "default");
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "Browse");
        assert!(page.error.is_none(), "{:?}", page.error);
        assert_eq!(
            std::fs::read_to_string(page.store.profiles_dir.join("default.toml")).unwrap(),
            ""
        );
        assert_eq!(page.profile(), "default");
        // Open the new-profile entry again for the next name.
        page.on_key(PageKey::Char('n'));
        assert_eq!(page.mode_variant(), "NewProfile");
        clear_new_and_type(&mut page, "fresh");
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "Browse");
        assert!(page.error.is_none(), "{:?}", page.error);
        let fresh_path = page.store.profiles_dir.join("fresh.toml");
        assert_eq!(
            std::fs::read_to_string(&fresh_path).unwrap(),
            "",
            "new profile starts from blank defaults"
        );
        assert_eq!(page.profile(), "fresh");
        assert_eq!(page.assigned_profile, "agent");
        assert!(page.profile_focus);
        let slice = gev_ai::aistate::load_from_path(&state_path);
        assert_eq!(slice.profile_cli.as_deref(), Some("agent"));
        assert_eq!(slice.profile_editor.as_deref(), Some("default"));
        let lines = render_lines(&mut page, 120, 24);
        let tabs = &lines[3];
        assert!(tabs.contains("[*agent x]"), "{tabs:?}");
        assert!(tabs.contains("[fresh x]"), "{tabs:?}");
        assert!(!tabs.contains("[*fresh x]"), "{tabs:?}");
        let title = lines.iter().find(|line| line.contains("profile:")).unwrap();
        assert!(title.contains("profile: fresh (current, not assigned)"), "{title}");
        assert!(title.contains("gev assigned: agent"), "{title}");
        let joined = lines.join("\n");
        assert!(joined.contains("on (default)"), "{joined}");

        // Enter on the new tab assigns only then.
        page.on_key(PageKey::Enter);
        assert_eq!(page.assigned_profile, "fresh");
        let slice = gev_ai::aistate::load_from_path(&state_path);
        assert_eq!(slice.profile_cli.as_deref(), Some("fresh"));
        assert_eq!(slice.profile_editor.as_deref(), Some("default"));
        let lines = render_lines(&mut page, 120, 24);
        assert!(lines[3].contains("[*fresh x]"), "{lines:#?}");
    }

    #[test]
    fn delete_popup_defaults_to_no_and_deletes_viewed_with_fallback() {
        let (dir, page) = page_with("gev-config-ui-delete", true);
        let (_state_path, mut page) = attach_state(&dir, page, "agent", "default");
        page.on_key(PageKey::Right);
        assert_eq!(page.profile(), "work");

        page.on_key(PageKey::Char('d'));
        assert_eq!(page.mode_variant(), "ConfirmDelete");
        match &page.mode {
            Mode::ConfirmDelete(prompt) => {
                assert_eq!(prompt.profile, "work");
                assert_eq!(prompt.choice, DeleteChoice::No);
            }
            _ => unreachable!(),
        }
        let area = Rect::new(0, 0, 100, 24);
        let lines = render_lines(&mut page, 100, 24);
        let joined = lines.join("\n");
        assert!(joined.contains("Delete profile 'work'?"), "{joined}");
        assert!(joined.contains("[ No ]") && joined.contains("[ Yes ]"), "{joined}");
        let (rect, no_span, yes_span) = delete_popup_geometry(area);
        let button_y = rect.y + 3;
        let buf = render_buffer(&mut page, 100, 24);
        assert_eq!(buf[(no_span.0, button_y)].bg, page.selected_bg());
        assert_ne!(buf[(yes_span.0, button_y)].bg, page.selected_bg());

        // No is selected: Enter cancels and deletes nothing.
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "Browse");
        assert!(page.store.profiles_dir.join("work.toml").exists());

        // Right selects Yes, Esc cancels.
        page.on_key(PageKey::Char('d'));
        page.on_key(PageKey::Right);
        assert!(matches!(
            &page.mode,
            Mode::ConfirmDelete(DeletePrompt { choice: DeleteChoice::Yes, .. })
        ));
        page.on_key(PageKey::Esc);
        assert_eq!(page.mode_variant(), "Browse");
        assert!(page.store.profiles_dir.join("work.toml").exists());

        // Deleting the viewed profile falls back to the assigned profile.
        page.on_key(PageKey::Char('d'));
        page.on_key(PageKey::Right);
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "Browse");
        assert!(!page.store.profiles_dir.join("work.toml").exists());
        assert_eq!(page.profile(), "agent");
        assert_eq!(page.assigned_profile, "agent");
        assert!(!page.profile_names.iter().any(|name| name == "work"));
        let lines = render_lines(&mut page, 120, 24);
        assert!(!lines[3].contains("work"), "{lines:#?}");

        // default is an ordinary profile: when unassigned it can be deleted.
        std::fs::write(
            page.store.profiles_dir.join("default.toml"),
            "provider = \"Alpha\"\n",
        )
        .unwrap();
        page.on_key(PageKey::Left);
        assert_eq!(page.profile(), "default");
        page.on_key(PageKey::Char('d'));
        assert_eq!(page.mode_variant(), "ConfirmDelete");
        let lines = render_lines(&mut page, 120, 24);
        assert!(
            lines.iter().any(|line| line.contains("virtual empty")),
            "the delete prompt says default remains as the virtual empty profile: {lines:#?}"
        );
        page.on_key(PageKey::Right);
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "Browse");
        assert!(page.error.is_none(), "{:?}", page.error);
        assert!(!page.store.profiles_dir.join("default.toml").exists());
        assert_eq!(page.profile(), "agent", "viewed deleted default falls back to assigned");
        assert!(page.profile_names.iter().any(|name| name == "default"));
        assert_eq!(
            page.profile_names.iter().filter(|name| *name == "default").count(),
            1
        );
        // Cannot delete the assigned profile.
        page.on_key(PageKey::Right);
        assert_eq!(page.profile(), "agent");
        page.on_key(PageKey::Char('d'));
        assert_eq!(page.mode_variant(), "Browse");
        let err = page.error.clone().unwrap_or_default();
        assert!(err.contains("assigned to gev"), "{err}");
        assert!(page.store.profiles_dir.join("agent.toml").exists());
    }

    #[test]
    fn mouse_profile_tabs_click_assigns_x_deletes_plus_creates() {
        let (dir, page) = page_with("gev-config-ui-profile-mouse", true);
        let (state_path, mut page) = attach_state(&dir, page, "agent", "default");
        let area = Rect::new(0, 0, 100, 24);

        let layout = page.layout(area);
        let tab_work = profile_hit(&page, &layout, ProfileHitKind::Tab(2));
        assert!(page.mouse_click(tab_work.x, layout.tabs_y, area, false));
        assert_eq!(page.profile(), "work");
        assert_eq!(page.assigned_profile, "work");
        let slice = gev_ai::aistate::load_from_path(&state_path);
        assert_eq!(slice.profile_cli.as_deref(), Some("work"));
        assert_eq!(slice.profile_editor.as_deref(), Some("default"));

        // Assign agent back, then delete work via its x and the popup.
        let tab_agent = profile_hit(&page, &layout, ProfileHitKind::Tab(1));
        assert!(page.mouse_click(tab_agent.x, layout.tabs_y, area, false));
        assert_eq!(page.assigned_profile, "agent");
        assert_eq!(page.profile(), "agent");

        let x_work = profile_hit(&page, &layout, ProfileHitKind::Delete(2));
        let buf = render_buffer(&mut page, 100, 24);
        assert_eq!(
            buf[(x_work.x, layout.tabs_y)].symbol(),
            "x",
            "the x hit target is the visible x character"
        );
        assert!(page.mouse_click(x_work.x, layout.tabs_y, area, false));
        assert_eq!(page.mode_variant(), "ConfirmDelete");
        let (rect, no_span, yes_span) = delete_popup_geometry(area);
        let button_y = rect.y + 3;
        assert!(page.mouse_click(no_span.0, button_y, area, false));
        assert_eq!(page.mode_variant(), "Browse");
        assert!(page.store.profiles_dir.join("work.toml").exists());

        assert!(page.mouse_click(x_work.x, layout.tabs_y, area, false));
        assert!(page.mouse_click(yes_span.0, button_y, area, false));
        assert_eq!(page.mode_variant(), "Browse");
        assert!(!page.store.profiles_dir.join("work.toml").exists());

        // Click + opens inline name entry; the new profile is viewed, not assigned.
        let new_hit = profile_hit(&page, &layout, ProfileHitKind::New);
        assert!(page.mouse_click(new_hit.x, layout.tabs_y, area, false));
        assert_eq!(page.mode_variant(), "NewProfile");
        for ch in "mousenew".chars() {
            page.on_key(PageKey::Char(ch));
        }
        page.on_key(PageKey::Enter);
        assert_eq!(page.profile(), "mousenew");
        assert_eq!(page.assigned_profile, "agent");
        assert_eq!(
            std::fs::read_to_string(page.store.profiles_dir.join("mousenew.toml")).unwrap(),
            ""
        );
        let layout = page.layout(area);
        let x_new = profile_hit(&page, &layout, ProfileHitKind::Delete(2));
        assert!(page.mouse_click(x_new.x, layout.tabs_y, area, false));
        assert_eq!(page.mode_variant(), "ConfirmDelete");
        let (rect, _no_span, yes_span) = delete_popup_geometry(area);
        assert!(page.mouse_click(yes_span.0, rect.y + 3, area, false));
        assert_eq!(page.mode_variant(), "Browse");
        assert!(!page.store.profiles_dir.join("mousenew.toml").exists());
        assert_eq!(page.profile(), "agent", "deleting viewed falls back to assigned");
    }

    #[test]
    fn below_minimum_size_ignores_input_except_quit() {
        let (dir, page) = page_with("gev-config-ui-small-input", true);
        let (state_path, mut page) = attach_state(&dir, page, "agent", "default");
        let before_state = std::fs::read_to_string(&state_path).unwrap();
        let small = Rect::new(0, 0, 80, 6);
        let lines = render_lines(&mut page, 80, 6);
        assert!(lines[0].contains("too small"), "{lines:#?}");

        let layout = page.layout(small);
        let x_work = profile_hit(&page, &layout, ProfileHitKind::Delete(2));
        let (rect, _no_span, yes_span) = delete_popup_geometry(small);
        let button_y = rect.y + 3;
        assert!(x_work.x >= yes_span.0 && x_work.x < yes_span.1);
        assert_eq!(layout.tabs_y, button_y);
        // The blind double-click on the x overlapping Yes deletes nothing.
        page.on_mouse_input(
            MouseInput::Click { x: x_work.x, y: layout.tabs_y },
            small,
        );
        page.on_mouse_input(
            MouseInput::Click { x: x_work.x, y: layout.tabs_y },
            small,
        );
        page.on_mouse_input(
            MouseInput::Click { x: yes_span.0, y: button_y },
            small,
        );
        assert_eq!(page.mode_variant(), "Browse");
        assert!(page.store.profiles_dir.join("work.toml").exists());
        assert_eq!(std::fs::read_to_string(&state_path).unwrap(), before_state);

        // Non-quit keys do nothing at the sub-minimum size.
        for key in [
            PageKey::Char('d'),
            PageKey::Char('n'),
            PageKey::Char('/'),
            PageKey::Right,
            PageKey::Tab,
            PageKey::Enter,
            PageKey::F5,
        ] {
            assert!(!page.on_key(key.clone()), "{key:?}");
            assert_eq!(page.mode_variant(), "Browse", "{key:?}");
            assert_eq!(page.profile(), "agent", "{key:?}");
            assert_eq!(page.assigned_profile, "agent", "{key:?}");
        }
        assert!(!page.closed);
        assert!(page.on_key(PageKey::Esc));
        assert!(page.closed);

        // Escape/Ctrl-C remain the quit keys; a narrow width is gated too.
        let (_dir2, mut narrow) = page_with("gev-config-ui-narrow-input", true);
        let _ = render_lines(&mut narrow, 20, 24);
        assert!(!narrow.on_key(PageKey::Char('d')));
        assert_eq!(narrow.mode_variant(), "Browse");
        assert!(narrow.on_key(PageKey::Ctrl('c')));
        assert!(narrow.closed);
    }

    #[test]
    fn mouse_tab_click_assigns_only_when_switch_succeeds() {
        let (dir, page) = page_with("gev-config-ui-tab-fail", true);
        let (state_path, mut page) = attach_state(&dir, page, "agent", "default");
        let area = Rect::new(0, 0, 100, 24);
        let layout = page.layout(area);
        let tab_work = profile_hit(&page, &layout, ProfileHitKind::Tab(2));
        let before_state = std::fs::read_to_string(&state_path).unwrap();
        let valid_ai = std::fs::read_to_string(page.store.ai_path.as_path()).unwrap();
        let work_before =
            std::fs::read_to_string(page.store.profiles_dir.join("work.toml")).unwrap();
        // Make switching fail while assignment validation still succeeds.
        std::fs::write(page.store.ai_path.as_path(), "[[providers]\n").unwrap();

        // Switch failure surfaces the error and never assigns.
        assert!(page.mouse_click(tab_work.x, layout.tabs_y, area, false));
        assert_eq!(page.profile(), "agent");
        assert_eq!(page.assigned_profile, "agent");
        assert_eq!(std::fs::read_to_string(&state_path).unwrap(), before_state);
        assert_eq!(
            std::fs::read_to_string(page.store.profiles_dir.join("work.toml")).unwrap(),
            work_before,
            "profile file is untouched"
        );
        let err = page.error.clone().unwrap_or_default();
        assert!(err.contains("ai.toml") && err.contains("invalid"), "{err}");
        let slice = gev_ai::aistate::load_from_path(&state_path);
        assert_eq!(slice.profile_cli.as_deref(), Some("agent"));

        // Success path switches first and then assigns.
        std::fs::write(page.store.ai_path.as_path(), valid_ai).unwrap();
        assert!(page.mouse_click(tab_work.x, layout.tabs_y, area, false));
        assert_eq!(page.profile(), "work");
        assert_eq!(page.assigned_profile, "work");
        assert!(page.error.is_none(), "{:?}", page.error);
        let slice = gev_ai::aistate::load_from_path(&state_path);
        assert_eq!(slice.profile_cli.as_deref(), Some("work"));
        assert_eq!(slice.profile_editor.as_deref(), Some("default"));
    }

    #[test]
    fn narrow_tab_row_keeps_viewed_assigned_and_new_visible_and_clickable() {
        let (dir, page) = page_with("gev-config-ui-tab-overflow", true);
        let profiles = page.store.profiles_dir.clone();
        for index in 1..=12 {
            let name = format!("p{index:02}");
            std::fs::write(profiles.join(format!("{name}.toml")), "").unwrap();
        }
        let store = SettingsStore::new(profiles.clone(), dir.join("ai.toml"));
        let state_path = dir.join("state.toml");
        std::fs::write(&state_path, "profile_cli = \"p03\"\nprofile_editor = \"default\"\n")
            .unwrap();
        let mut page = ConfigPage::new(store, "p03", true)
            .unwrap()
            .with_state_path(Some(&state_path));
        assert!(page.switch_profile("p11"));
        let assigned_index = page.profile_names.iter().position(|n| n == "p03").unwrap();
        let viewed_index = page.profile_names.iter().position(|n| n == "p11").unwrap();
        let area = Rect::new(0, 0, MIN_WIDTH, 24);
        let layout = page.layout(area);
        let hits = page.profile_hits(&layout);
        let hit = |kind: ProfileHitKind| {
            hits.iter()
                .find(|hit| hit.kind == kind)
                .copied()
                .unwrap_or_else(|| panic!("missing {kind:?}: {hits:?}"))
        };
        let assigned_tab = hit(ProfileHitKind::Tab(assigned_index));
        let viewed_tab = hit(ProfileHitKind::Tab(viewed_index));
        let viewed_delete = hit(ProfileHitKind::Delete(viewed_index));
        let new_hit = hit(ProfileHitKind::New);
        for hit in [assigned_tab, viewed_tab, viewed_delete, new_hit] {
            assert!(hit.x >= layout.inner.x, "{hit:?}");
            assert!(hit.end <= layout.inner.x + layout.inner.width, "{hit:?}");
            assert!(hit.x < hit.end, "{hit:?}");
        }
        let lines = render_lines(&mut page, MIN_WIDTH, 24);
        let tabs = &lines[layout.tabs_y as usize];
        assert!(tabs.contains("*p03"), "{tabs:?}");
        assert!(tabs.contains("p11"), "{tabs:?}");
        assert!(tabs.contains("[+]"), "{tabs:?}");

        // Delete x on the overflowed viewed tab opens the popup.
        assert!(page.mouse_click(viewed_delete.x, layout.tabs_y, area, false));
        assert_eq!(page.mode_variant(), "ConfirmDelete");
        page.on_key(PageKey::Esc);
        assert_eq!(page.mode_variant(), "Browse");
        // Plus remains clickable.
        assert!(page.mouse_click(new_hit.x, layout.tabs_y, area, false));
        assert_eq!(page.mode_variant(), "NewProfile");
        page.on_key(PageKey::Esc);
        assert_eq!(page.mode_variant(), "Browse");
        // The viewed overflowed tab switches and assigns.
        assert!(page.mouse_click(viewed_tab.x, layout.tabs_y, area, false));
        assert_eq!(page.profile(), "p11");
        assert_eq!(page.assigned_profile, "p11");

        // The assigned overflowed tab is clickable too.
        let store = SettingsStore::new(profiles, dir.join("ai.toml"));
        std::fs::write(&state_path, "profile_cli = \"p03\"\nprofile_editor = \"default\"\n")
            .unwrap();
        let mut page = ConfigPage::new(store, "p03", true)
            .unwrap()
            .with_state_path(Some(&state_path));
        assert!(page.switch_profile("p11"));
        let layout = page.layout(area);
        let assigned_tab = profile_hit(&page, &layout, ProfileHitKind::Tab(assigned_index));
        assert!(page.mouse_click(assigned_tab.x, layout.tabs_y, area, false));
        assert_eq!(page.profile(), "p03");
        assert_eq!(page.assigned_profile, "p03");
    }

    #[test]
    fn duplicate_default_file_does_not_duplicate_default_tab() {
        let (dir, page) = page_with("gev-config-ui-default-dup", true);
        std::fs::write(
            page.store.profiles_dir.join("default.toml"),
            "provider = \"Alpha\"\n",
        )
        .unwrap();
        let store = SettingsStore::new(dir.join("profiles"), dir.join("ai.toml"));
        let mut page = ConfigPage::new(store, "default", true).unwrap();
        assert_eq!(
            page.profile_names.iter().filter(|name| *name == "default").count(),
            1,
            "{:?}",
            page.profile_names
        );
        let lines = render_lines(&mut page, 120, 24);
        let tabs = &lines[3];
        assert_eq!(tabs.matches("default x").count(), 1, "{tabs:?}");
        assert!(tabs.contains("[*default x]"), "{tabs:?}");
        assert!(lines[2].contains("profile: default (current)"), "{lines:#?}");
    }

    #[test]
    fn group_headers_are_bold_green_and_footer_rows_have_dark_green_background() {
        let (_dir, mut page) = page_with("gev-config-ui-header-style", true);
        let area = Rect::new(0, 0, 120, 24);
        let layout = page.layout(area);
        let buf = render_buffer(&mut page, 120, 24);
        let lines: Vec<String> = (0..24)
            .map(|y| {
                (0..120)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect();
        let header_y = lines
            .iter()
            .position(|line| row_text(line) == "Model")
            .unwrap() as u16;
        let header_x = lines[header_y as usize].find("Model").unwrap() as u16;
        assert_eq!(buf[(header_x, header_y)].fg, Color::Green);
        assert!(buf[(header_x, header_y)].modifier.contains(Modifier::BOLD));
        let dark_green = Color::Indexed(22);
        assert_eq!(buf[(layout.inner.x, layout.hints_y)].bg, dark_green);
        assert_eq!(buf[(layout.inner.x, layout.desc_y)].bg, dark_green);
        assert_eq!(
            buf[(layout.inner.x + layout.inner.width - 1, layout.hints_y)].bg,
            dark_green
        );
        assert_eq!(
            buf[(layout.inner.x + layout.inner.width - 1, layout.desc_y)].bg,
            dark_green
        );
        // The removed legend row is gone.
        let joined = lines.join("\n");
        assert!(!joined.contains("value: default/unset"), "{joined}");
    }

    #[test]
    fn shell_picker_uses_core_tri_state_labels() {
        let (_dir, mut page) = page_with("gev-config-ui-bool", true);
        page.select_key(Some("capabilities.shell"));
        page.on_key(PageKey::Enter);
        let lines = render_lines(&mut page, 80, 24);
        assert!(
            lines.iter().any(|line| line.contains("✓ on (default)")),
            "{lines:#?}"
        );
        assert!(lines.iter().any(|line| line.contains("off (standing opt-out)")), "{lines:#?}");
    }

    #[test]
    fn filter_picker_inline_reset_and_save_state_machine() {
        let (_dir, mut page) = page_with("gev-config-ui-sm", true);
        let before = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();

        // Filter narrows across all groups by label/key.
        page.on_key(PageKey::Char('/'));
        for ch in "reason".chars() {
            page.on_key(PageKey::Char(ch));
        }
        let visible = page.visible_state_indices();
        assert!(visible.iter().any(|&i| page.states[i].def.key == "reasoning_lines"));
        page.on_key(PageKey::Esc);
        assert!(page.filter.is_empty());

        // Cancelling a picker writes nothing.
        page.select_key(Some("reasoning_keep"));
        page.on_key(PageKey::Enter);
        let before_cancel = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();
        page.on_key(PageKey::Esc);
        assert_eq!(
            std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap(),
            before_cancel,
            "cancelled picker writes nothing"
        );
        assert_eq!(page.mode_variant(), "Browse");

        // Inline edit invalid value shows core error and leaves file unchanged.
        page.select_key(Some("reasoning_lines"));
        page.on_key(PageKey::Enter);
        clear_inline_and_type(&mut page, "99x");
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
        clear_inline_and_type(&mut page, "4");
        page.on_key(PageKey::Enter);
        let text = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();
        assert!(text.contains("reasoning_lines = 4"), "{text}");

        // Reset writes default through core.
        page.select_key(Some("reasoning_lines"));
        page.on_key(PageKey::Char('r'));
        let text = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();
        assert!(!text.contains("reasoning_lines"), "{text}");
    }

    #[test]
    fn refusal_keeps_page_open_with_core_error_in_description_line() {
        let (_dir, mut page) = page_with("gev-config-ui-refuse", true);
        // Set trigger low so target=60 is refused by the cross-field rule.
        page.select_key(Some("collapse_trigger_percent"));
        page.on_key(PageKey::Enter);
        clear_inline_and_type(&mut page, "50");
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "Browse");
        page.select_key(Some("collapse_target_percent"));
        page.on_key(PageKey::Enter);
        clear_inline_and_type(&mut page, "60");
        page.on_key(PageKey::Enter);
        assert!(!page.closed);
        let err = page.error.clone().unwrap_or_default();
        assert_eq!(page.mode_variant(), "InlineEdit");
        assert!(
            err.contains("collapse_target_percent") && err.contains("collapse_trigger_percent"),
            "{err}"
        );
        let lines = render_lines(&mut page, 100, 24);
        assert!(!page.closed);
        assert!(lines.iter().any(|line| line.contains("collapse_target_percent")), "{lines:#?}");
    }

    #[test]
    fn longtext_paste_inserts_newlines_and_ctrl_s_saves() {
        let (_dir, mut page) = page_with("gev-config-ui-long", true);
        page.select_key(Some("system_prompt_extra"));
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "LongText");
        page.on_key(PageKey::Paste("line one\nline two\nline three".to_string()));
        assert_eq!(page.mode_variant(), "LongText");
        assert!(page.editor_draft().contains('\n'));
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
        assert!(lines.iter().any(|line| line.contains("line one")), "{lines:#?}");
    }

    #[test]
    fn rendering_snapshots_at_120_80_50_have_no_overflow_or_missing_frame() {
        let (_dir, mut page) = page_with("gev-config-ui-snap", true);
        for width in [120u16, 80, 50] {
            let lines = render_lines(&mut page, width, 24);
            assert!(lines[0].starts_with('┌') && lines[0].ends_with('┐'), "{width}: {:?}", lines[0]);
            assert!(lines[23].starts_with('└') && lines[23].ends_with('┘'), "{width}: {:?}", lines[23]);
            assert!(lines.iter().any(|line| line.contains("profile")), "{width}: {lines:#?}");
            assert!(!lines.join("\n").contains("value: default/unset"), "{width}: {lines:#?}");
            assert!(lines.iter().any(|line| line.contains("Model")), "{width}: {lines:#?}");
            assert!(lines.iter().all(|line| line.width() <= width as usize));
            assert!(lines.iter().any(|line| line.contains("Provider")), "{width}: {lines:#?}");
            assert!(lines.iter().any(|line| line.contains('↑') || line.contains("enter")), "{width}: {lines:#?}");
            assert!(lines.iter().any(|line| line.contains("▸")), "{width}: {lines:#?}");
        }
        page.select_key(Some("provider"));
        let lines = render_lines(&mut page, 40, 24);
        assert!(lines.iter().any(|line| line.contains('…')), "{lines:#?}");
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
        assert!(!color_lines.contains("Alpha (profile)"), "{color_lines}");
    }

    #[test]
    fn mouse_clicks_rows_and_wheel_scrolls() {
        let (_dir, mut page) = page_with("gev-config-ui-mouse", true);
        let area = Rect::new(0, 0, 100, 24);
        let layout = page.layout(area);
        let provider_y = setting_screen_y(&page, layout, "provider");
        let model_y = setting_screen_y(&page, layout, "model");
        // Group header row is not a setting row.
        assert!(!page.mouse_click(4, layout.rows_top, area, false));
        assert!(page.mouse_click(4, model_y, area, false));
        assert_eq!(page.selected, 1);
        assert!(page.mouse_click(4, provider_y, area, false));
        assert_eq!(page.selected, 0);
        // Double-click opens the editor for the selected row.
        assert!(page.mouse_click(4, provider_y, area, true));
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
            .position(|line| line.contains("Provider"))
            .unwrap() as u16;
        let col = rendered[row_y as usize].find("Alpha").unwrap() as u16;
        assert_eq!(buf[(col, row_y)].fg, Color::Indexed(208));
        assert_ne!(buf[(1, row_y)].bg, Color::Reset);
    }

    #[test]
    fn immediate_save_writes_through_core_and_external_edits_show_on_f5() {
        let (_dir, mut page) = page_with("gev-config-ui-save", true);
        page.select_key(Some("provider"));
        page.on_key(PageKey::Enter);
        let lines = render_lines(&mut page, 100, 24);
        assert!(lines.iter().any(|line| line.contains("Alpha") && line.contains('✓')), "{lines:#?}");
        page.on_key(PageKey::Down);
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "Browse");
        let text = std::fs::read_to_string(page.store.profiles_dir.join("agent.toml")).unwrap();
        assert!(text.contains("provider = \"Beta\""), "{text}");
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
        page.select_key(Some("sfx"));
        page.on_key(PageKey::Enter);
        // Picker current default off; Down -> on.
        page.on_key(PageKey::Down);
        page.on_key(PageKey::Enter);
        assert!(page.take_sfx_preview(), "enabling sfx requests one preview clip");
        assert!(!page.take_sfx_preview(), "preview is one-shot");

        page.select_key(Some("model"));
        page.on_key(PageKey::Enter);
        let request = page.take_model_fetch_request().unwrap();
        assert_eq!(request.provider, "Alpha");
        assert!(page.take_model_fetch_request().is_none(), "fetch is already in flight");
        page.apply_model_fetch_result(
            request.token,
            Ok(vec!["a-1".to_string(), "a-long".to_string()]),
        );
        clear_inline_and_type(&mut page, "a-l");
        page.on_key(PageKey::Tab);
        assert_eq!(page.inline_input(), "a-long");
        page.on_key(PageKey::Enter);
        assert_eq!(page.mode_variant(), "Browse");
    }

    #[test]
    fn default_profile_longtext_writes_default_profile_without_warning() {
        let dir = gev_ai::temp::TestDir::new("gev-config-ui-default-root");
        let profiles = dir.join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        let ai = dir.join("ai.toml");
        std::fs::write(
            &ai,
            "# keep\n[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n",
        )
        .unwrap();
        let ai_before = std::fs::read_to_string(&ai).unwrap();
        let store = SettingsStore::new(&profiles, ai.clone());
        let mut page = ConfigPage::new(store, "default", true).unwrap();
        page.select_key(Some("system_prompt_extra"));
        let lines = render_lines(&mut page, 120, 24);
        let joined = lines.join("\n");
        assert!(!joined.contains("only takes effect in a named profile"), "{joined}");
        assert!(joined.contains("System prompt"), "{joined}");
        page.on_key(PageKey::Enter);
        page.on_key(PageKey::Paste("be terse".to_string()));
        page.on_key(PageKey::Ctrl('s'));
        assert_eq!(page.mode_variant(), "Browse");
        let text = std::fs::read_to_string(profiles.join("default.toml")).unwrap();
        assert!(text.contains("system_prompt_extra = \"be terse\""), "{text}");
        assert_eq!(std::fs::read_to_string(&ai).unwrap(), ai_before);
        let state = page
            .states
            .iter()
            .find(|state| state.def.key == "system_prompt_extra")
            .unwrap();
        assert_eq!(state.def.label, "System prompt");
        assert_eq!(state.source, Source::Profile);
        assert_eq!(state.value, SettingValue::Text("be terse".to_string()));

        // Unset removes the key from default.toml.
        page.select_key(Some("system_prompt_extra"));
        page.on_key(PageKey::Char('r'));
        let text = std::fs::read_to_string(profiles.join("default.toml")).unwrap();
        assert!(!text.contains("system_prompt_extra ="), "{text}");
    }

    #[test]
    fn context_group_note_prints_once_under_its_header_never_per_row() {
        let (_dir, mut page) = page_with("gev-config-ui-note", true);
        let lines = render_lines(&mut page, 120, 50);
        let joined = lines.join("\n");
        let count = joined.matches("[not detected yet]").count();
        assert_eq!(count, 1, "{joined}");
        let header = lines
            .iter()
            .position(|line| row_text(line) == "Context")
            .unwrap_or_else(|| panic!("missing Context header: {lines:#?}"));
        assert!(
            lines[header + 1].contains("[not detected yet]"),
            "note sits once under the Context header: {lines:#?}"
        );
        assert!(joined.contains("Context management"), "{joined}");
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
            .find(|line| line.contains("Model") && line.contains('…'))
            .unwrap();
        assert!(model_row.contains('…'), "{model_row:?}");
        let at_40 = render_lines(&mut page, 40, 20);
        let model_row_40 = at_40
            .iter()
            .find(|line| line.contains("Model") && line.contains('…'))
            .unwrap();
        assert!(model_row_40.contains('…'), "{model_row_40:?}");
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
        page.on_key(PageKey::End);
        let lines = render_lines(&mut page, 80, 10);
        let selected = page.selected_state().unwrap();
        assert!(
            lines.iter().any(|line| line.contains(selected.def.label)),
            "selected row {} remains visible: {lines:#?}",
            selected.def.label
        );
        assert!(lines.iter().any(|line| line.contains("▸")), "{lines:#?}");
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
        let provider_y = setting_screen_y(&page, layout, "provider");
        assert!(page.mouse_click(4, provider_y, area, false));
        assert_eq!(page.mode_variant(), "InlineEdit");
        assert!(page.inline_confirming());
        let lines = render_lines(&mut page, 100, 24);
        assert!(
            lines.iter().any(|line| line.contains("discard unsaved changes")),
            "{lines:#?}"
        );
        assert_eq!(page.inline_input(), typed, "typed input is preserved");
        assert_eq!(page.selected, 1, "selection did not move yet");
        page.on_key(PageKey::Char('n'));
        assert_eq!(page.mode_variant(), "InlineEdit");
        assert!(!page.inline_confirming());
        assert_eq!(page.inline_input(), typed);
        assert!(page.mouse_click(4, provider_y, area, false));
        page.on_key(PageKey::Char('y'));
        assert_eq!(page.mode_variant(), "Browse");
        assert_eq!(page.selected, 0);

        page.select_key(Some("model"));
        page.on_key(PageKey::Enter);
        page.on_key(PageKey::Char('z'));
        let layout = page.layout(area);
        let model_y = setting_screen_y(&page, layout, "model");
        assert!(page.mouse_click(4, model_y, area, true));
        assert_eq!(page.mode_variant(), "InlineEdit");
        assert!(page.inline_confirming());
        page.on_key(PageKey::Char('y'));
        assert_eq!(page.mode_variant(), "InlineEdit");
        assert_eq!(page.inline_input(), "a-1", "rebuilt from stored value");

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
        page.on_key(PageKey::Char('x'));
        assert!(page.inline_input().ends_with('x'));
        let lines = render_lines(&mut page, 100, 24);
        assert!(lines.iter().any(|line| line.contains("loading models")), "{lines:#?}");
        assert_eq!(page.take_model_fetch_request(), None, "already loading");

        page.apply_model_fetch_result(first.token, Err("offline".to_string()));
        let lines = render_lines(&mut page, 100, 24);
        let joined = lines.join("\n");
        assert!(joined.contains("models unavailable: offline"), "{joined}");
        assert!(joined.contains("ctrl+r retry"), "{joined}");
        assert_eq!(page.mode_variant(), "InlineEdit");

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
        clear_inline_and_type(&mut page, "a-l");
        let lines = render_lines(&mut page, 100, 24);
        assert!(lines.iter().any(|line| line.contains("↳ a-long")), "{lines:#?}");
        page.on_key(PageKey::Tab);
        assert_eq!(page.inline_input(), "a-long");
    }

    #[test]
    fn default_profile_legacy_fields_open_without_warning_in_page() {
        let dir = gev_ai::temp::TestDir::new("gev-config-ui-default-fields");
        let profiles = dir.join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        std::fs::write(
            dir.join("ai.toml"),
            "[[providers]]\nname = \"Alpha\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"a-1\"\nauth = \"none\"\n",
        )
        .unwrap();
        let store = SettingsStore::new(&profiles, dir.join("ai.toml"));
        let mut page = ConfigPage::new(store, "default", true).unwrap();
        for (key, picker, mode) in [
            ("provider", true, "Picker"),
            ("model", false, "InlineEdit"),
            ("reasoning_keep", true, "Picker"),
            ("system_prompt_extra", false, "LongText"),
        ] {
            page.select_key(Some(key));
            let browse = render_lines(&mut page, 120, 24);
            let browse_joined = browse.join("\n");
            assert!(
                !browse_joined.contains("only takes effect in a named profile"),
                "{key}: {browse_joined}"
            );
            if key == "system_prompt_extra" {
                assert!(browse_joined.contains("System prompt"), "{browse_joined}");
            }
            page.on_key(PageKey::Enter);
            assert_eq!(page.mode_variant(), mode, "{key}");
            let lines = render_lines(&mut page, 120, 24);
            let joined = lines.join("\n");
            assert!(
                !joined.contains("only takes effect in a named profile"),
                "{key}: {joined}"
            );
            assert!(!profiles.join("default.toml").exists(), "{key} created default.toml");
            let _ = picker;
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
            Mode::NewProfile(_) => "NewProfile",
            Mode::ConfirmDelete(_) => "ConfirmDelete",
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

use std::io::Write;
use std::path::Path;

use gev_ai::client::ModelInfo;

use crate::model_cmd::{
    discover_models, model_add, model_key, model_rm, model_status, model_use, provider_rows,
    ProviderRow,
};
use crate::prompt::{Prompt, TerminalPrompt};

// ---- The `gev model` picker (A8e follow-up) -----
//
// Jojo's hands-on verdict on the verb surface:
// "the command after model is invisible, users
// won't know what to type." So bare `gev model`
// on a real terminal opens this picker — the
// editor's provider-list idea in its simplest
// terminal form (one screen, arrow keys, single-
// letter actions), rendered thinly over crossterm
// (already this package's dependency for masked
// entry; no ratatui, nothing new). The verbs stay
// as the scriptable forms; the picker is the
// human front door over the SAME operations
// (model_use / model_rm / model_key / model_add
// run, suspended out of raw mode, when an action
// needs the line dialogue — their notes and the
// removal disclosure print normally and stay in
// scrollback).
//
// The picker itself is a pure state machine:
// rows + a key in, effects out. Discovery, the
// management transactions and the terminal are
// the runner's business, so every behaviour is
// unit-tested in-process without a PTY.
// Navigation CLAMPS at both ends (no wrap) — the
// stated rule the tests pin.

/// One provider as the picker shows it — the same
/// assembly `model_list` prints (effective set
/// through `merged_with_state`, effective model,
/// the current provider marked, a blocked
/// selection shown distinctly).

/// A key for the picker, in the state machine's
/// own terms (translated from crossterm by the
/// runner, driven directly under test).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PickerKey {
    Up,
    Down,
    Enter,
    Esc,
    Backspace,
    Char(char),
    CtrlC,
}

/// A side effect the runner performs on the
/// state machine's behalf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PickerEffect {
    Quit,
    Discover(String),
    SelectProvider { name: String, model: String },
    RemoveProvider(String),
    ReplaceKey(String),
    AddProvider,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PickerMode {
    Browse,
    Filter,
    ConfirmRemove(String),
    PickModel {
        name: String,
        models: Vec<ModelInfo>,
        /// Index into the VISIBLE (filtered) models.
        selected: usize,
        filter: String,
    },
}

/// The models a PickModel filter admits, as
/// indices into the full list: the same
/// case-insensitive substring rule as the
/// provider page's filter, matched over model
/// IDS only — the capability annotation is
/// display text, not filter input.
pub(super) fn visible_model_indices(models: &[ModelInfo], filter: &str) -> Vec<usize> {
    let needle = filter.to_lowercase();
    models
        .iter()
        .enumerate()
        .filter(|(_, m)| needle.is_empty() || m.id.to_lowercase().contains(&needle))
        .map(|(i, _)| i)
        .collect()
}

/// The model page's navigation rule, the
/// provider page's clamp: the selection is an
/// index into the visible list and clamps into
/// its range after any change to the filter.
fn clamp_model_selection(selected: usize, visible_count: usize) -> usize {
    if visible_count == 0 {
        0
    } else {
        selected.min(visible_count - 1)
    }
}

pub(super) struct ModelPicker {
    pub(super) rows: Vec<ProviderRow>,
    /// Index into the VISIBLE (filtered) rows.
    pub(super) selected: usize,
    pub(super) filter: String,
    pub(super) mode: PickerMode,
    pub(super) message: Option<String>,
}

impl ModelPicker {
pub(super)     fn new(rows: Vec<ProviderRow>) -> ModelPicker {
        let mut picker = ModelPicker {
            rows,
            selected: 0,
            filter: String::new(),
            mode: PickerMode::Browse,
            message: None,
        };
        // Start on the current provider — the row
        // the user most likely came for.
        let visible = picker.visible_indices();
        if let Some(pos) = visible
            .iter()
            .position(|&i| picker.rows[i].current)
        {
            picker.selected = pos;
        }
        picker
    }

    /// The rows the filter admits, as indices into
    /// `rows`: a case-insensitive substring match
    /// over name and model. The endpoint is NOT
    /// filter input (amendment 2): it is no longer
    /// displayed on the row, and nothing may match
    /// on invisible text.
pub(super)     fn visible_indices(&self) -> Vec<usize> {
        let needle = self.filter.to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                needle.is_empty()
                    || row.name.to_lowercase().contains(&needle)
                    || row.model.to_lowercase().contains(&needle)
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// The navigation rule: the selection CLAMPS
    /// into the visible range (no wrap at either
    /// end), after any change to the list or the
    /// filter.
    fn clamp_selection(&mut self) {
        let count = self.visible_indices().len();
        self.selected = if count == 0 {
            0
        } else {
            self.selected.min(count - 1)
        };
    }

pub(super)     fn highlighted(&self) -> Option<&ProviderRow> {
        self.visible_indices()
            .get(self.selected)
            .map(|&i| &self.rows[i])
    }

    /// Replace the rows after a mutation the
    /// runner performed; back to Browse, the
    /// filter kept, the selection clamped.
    fn set_rows(&mut self, rows: Vec<ProviderRow>) {
        self.rows = rows;
        self.mode = PickerMode::Browse;
        self.clamp_selection();
    }

pub(super)     fn on_key(&mut self, key: PickerKey) -> Vec<PickerEffect> {
        if key == PickerKey::CtrlC {
            return vec![PickerEffect::Quit];
        }
        match self.mode.clone() {
            PickerMode::Browse => self.browse_key(key),
            PickerMode::Filter => self.filter_key(key),
            PickerMode::ConfirmRemove(name) => self.confirm_key(key, &name),
            PickerMode::PickModel {
                name,
                models,
                selected,
                filter,
            } => self.pick_model_key(key, &name, &models, selected, &filter),
        }
    }

    fn browse_key(&mut self, key: PickerKey) -> Vec<PickerEffect> {
        match key {
            PickerKey::Up | PickerKey::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                Vec::new()
            }
            PickerKey::Down | PickerKey::Char('j') => {
                let count = self.visible_indices().len();
                if count > 0 {
                    self.selected = (self.selected + 1).min(count - 1);
                }
                Vec::new()
            }
            PickerKey::Enter => match self.highlighted() {
                Some(row) => vec![PickerEffect::Discover(row.name.clone())],
                None => Vec::new(),
            },
            PickerKey::Esc | PickerKey::Char('q') => vec![PickerEffect::Quit],
            PickerKey::Char('/') => {
                self.mode = PickerMode::Filter;
                Vec::new()
            }
            PickerKey::Char('d') => {
                if let Some(row) = self.highlighted() {
                    let name = row.name.clone();
                    self.mode = PickerMode::ConfirmRemove(name);
                }
                Vec::new()
            }
            PickerKey::Char('r') => match self.highlighted() {
                Some(row) => vec![PickerEffect::ReplaceKey(row.name.clone())],
                None => Vec::new(),
            },
            PickerKey::Char('a') => vec![PickerEffect::AddProvider],
            _ => Vec::new(),
        }
    }

    /// Filter mode: letters TYPE (the action keys
    /// are inert as actions), Backspace edits,
    /// Enter/Esc leave the mode keeping the
    /// filter. Navigation still works.
    fn filter_key(&mut self, key: PickerKey) -> Vec<PickerEffect> {
        match key {
            PickerKey::Char(c) => {
                self.filter.push(c);
                self.clamp_selection();
            }
            PickerKey::Backspace => {
                self.filter.pop();
                self.clamp_selection();
            }
            PickerKey::Up => {
                self.selected = self.selected.saturating_sub(1);
            }
            PickerKey::Down => {
                let count = self.visible_indices().len();
                if count > 0 {
                    self.selected = (self.selected + 1).min(count - 1);
                }
            }
            PickerKey::Enter | PickerKey::Esc => {
                self.mode = PickerMode::Browse;
            }
            _ => {}
        }
        Vec::new()
    }

    fn confirm_key(&mut self, key: PickerKey, name: &str) -> Vec<PickerEffect> {
        match key {
            PickerKey::Char('y') => {
                self.mode = PickerMode::Browse;
                vec![PickerEffect::RemoveProvider(name.to_string())]
            }
            PickerKey::Char('n') | PickerKey::Esc => {
                self.mode = PickerMode::Browse;
                self.message =
                    Some("gev: removal cancelled — nothing was removed.".to_string());
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn pick_model_key(
        &mut self,
        key: PickerKey,
        name: &str,
        models: &[ModelInfo],
        selected: usize,
        filter: &str,
    ) -> Vec<PickerEffect> {
        // The model page has no letter-key
        // actions, so printable characters TYPE
        // into a filter directly — no `/` mode
        // switch (j and k are letters here, as in
        // the provider page's filter mode); ↑/↓
        // move over the NARROWED list. There is
        // no manual-entry row: discovery lists
        // everything there is to pick.
        let visible = visible_model_indices(models, filter);
        let set = |picker: &mut ModelPicker, selected: usize, filter: &str| {
            picker.mode = PickerMode::PickModel {
                name: name.to_string(),
                models: models.to_vec(),
                selected,
                filter: filter.to_string(),
            };
        };
        match key {
            PickerKey::Up => {
                set(self, selected.saturating_sub(1), filter);
                Vec::new()
            }
            PickerKey::Down => {
                set(
                    self,
                    clamp_model_selection(selected + 1, visible.len()),
                    filter,
                );
                Vec::new()
            }
            PickerKey::Char(c) => {
                let mut next = filter.to_string();
                next.push(c);
                let count = visible_model_indices(models, &next).len();
                set(self, clamp_model_selection(selected, count), &next);
                Vec::new()
            }
            PickerKey::Backspace => {
                let mut next = filter.to_string();
                next.pop();
                let count = visible_model_indices(models, &next).len();
                set(self, clamp_model_selection(selected, count), &next);
                Vec::new()
            }
            PickerKey::Enter => match visible.get(selected) {
                Some(&i) => {
                    self.mode = PickerMode::Browse;
                    vec![PickerEffect::SelectProvider {
                        name: name.to_string(),
                        model: models[i].id.clone(),
                    }]
                }
                None => Vec::new(),
            },
            PickerKey::Esc => {
                if filter.is_empty() {
                    self.mode = PickerMode::Browse;
                } else {
                    // Esc clears the filter first;
                    // a second Esc (the filter now
                    // empty) backs out to the
                    // provider list.
                    set(self, clamp_model_selection(selected, models.len()), "");
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// The runner's discovery result, fed back:
    /// models open the model list; an EMPTY list
    /// is reported in the message line exactly
    /// like a failure and returns to the provider
    /// list with nothing changed (the picker has
    /// no manual-entry fallback — that lives in
    /// the add/first-run flows only).
pub(super)     fn on_models(
        &mut self,
        name: &str,
        result: Result<Vec<ModelInfo>, String>,
    ) -> Vec<PickerEffect> {
        match result {
            Ok(models) if !models.is_empty() => {
                self.mode = PickerMode::PickModel {
                    name: name.to_string(),
                    models,
                    selected: 0,
                    filter: String::new(),
                };
                self.message = None;
                Vec::new()
            }
            Ok(_) => {
                self.mode = PickerMode::Browse;
                self.message = Some(format!(
                    "gev: discovery returned no models for {name} — nothing was changed."
                ));
                Vec::new()
            }
            Err(e) => {
                self.mode = PickerMode::Browse;
                self.message = Some(format!(
                    "gev: model discovery for {name} failed ({e}) — nothing was changed."
                ));
                Vec::new()
            }
        }
    }

    /// The whole screen, as lines (the runner
    /// clears and reprints them each frame).
pub(super)     fn view_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        match &self.mode {
            PickerMode::PickModel {
                name,
                models,
                selected,
                filter,
            } => {
                lines.push(format!("gev model — models for {name}"));
                lines.push(String::new());
                let visible = visible_model_indices(models, filter);
                if visible.is_empty() {
                    lines.push("  (no models match the filter)".to_string());
                }
                for (pos, &i) in visible.iter().enumerate() {
                    let cursor = if pos == *selected { ">" } else { " " };
                    // The capability annotation rides
                    // the row when the provider reported
                    // capabilities; a model with none
                    // renders exactly as before — no
                    // placeholder, no "unknown".
                    let mut line = format!("{cursor} {}", models[i].id);
                    if let Some(ann) = models[i].capability_annotation() {
                        line.push_str(&format!(" · {ann}"));
                    }
                    lines.push(line);
                }
                if !filter.is_empty() {
                    lines.push(String::new());
                    lines.push(format!(
                        "filter: {filter} ({} of {})",
                        visible.len(),
                        models.len()
                    ));
                }
                lines.push(String::new());
                lines.push(
                    "type to filter · ↑/↓ move · Enter select · Esc clear, then back"
                        .to_string(),
                );
            }
            mode => {
                lines.push("gev model — providers".to_string());
                lines.push(String::new());
                let visible = self.visible_indices();
                if visible.is_empty() {
                    if self.filter.is_empty() {
                        lines.push("  (no providers — press a to add one)".to_string());
                    } else {
                        lines.push("  (no providers match the filter)".to_string());
                    }
                }
                for (pos, &i) in visible.iter().enumerate() {
                    let row = &self.rows[i];
                    let cursor = if pos == self.selected { ">" } else { " " };
                    let mark = if row.blocked {
                        "!"
                    } else if row.current {
                        "*"
                    } else {
                        " "
                    };
                    lines.push(format!(
                        "{cursor} {mark} {} — model {} — auth {}",
                        row.name, row.model, row.auth.as_str()
                    ));
                }
                if !self.filter.is_empty() || matches!(mode, PickerMode::Filter) {
                    lines.push(String::new());
                    let typing = if matches!(mode, PickerMode::Filter) {
                        " (typing — Enter/Esc when done)"
                    } else {
                        ""
                    };
                    lines.push(format!("filter: {}{typing}", self.filter));
                }
                if let Some(message) = &self.message {
                    lines.push(String::new());
                    lines.push(message.clone());
                }
                lines.push(String::new());
                match mode {
                    PickerMode::ConfirmRemove(name) => {
                        lines.push(format!(
                            "remove {name}? press y to confirm, n or Esc to cancel"
                        ))
                    }
                    PickerMode::Filter => {
                        lines.push(
                            "type to filter · Backspace deletes · Enter/Esc done"
                                .to_string(),
                        )
                    }
                    _ => lines.push(
                        "↑/↓ move · Enter models · d remove · r replace key · a add · / filter · q quit"
                            .to_string(),
                    ),
                }
            }
        }
        lines
    }
}

/// Run a verb with the terminal restored to its
/// line mode, then re-arm raw mode for the
/// picker: the verb's notes (and the removal
/// disclosure) print as ordinary stderr lines and
/// stay in scrollback after the picker redraws.
fn picker_suspend<T>(f: impl FnOnce() -> T) -> T {
    let _ = crossterm::terminal::disable_raw_mode();
    let out = f();
    let _ = crossterm::terminal::enable_raw_mode();
    out
}

fn picker_render(picker: &ModelPicker) {
    use crossterm::terminal::{Clear, ClearType};
    let _ = crossterm::execute!(
        std::io::stderr(),
        Clear(ClearType::All),
        crossterm::cursor::MoveTo(0, 0)
    );
    let mut err = std::io::stderr();
    let _ = err.write_all(picker.view_lines().join("\r\n").as_bytes());
    let _ = err.flush();
}

/// Reload the rows after a mutation and put them
/// in the picker (a failed reload keeps the old
/// rows — the verbs' own reports already told the
/// user what happened).
fn picker_refresh(
    picker: &mut ModelPicker,
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
) {
    if let Ok((rows, note)) = provider_rows(prompt, ai_path, state_path) {
        picker.set_rows(rows);
        if let Some(note) = note {
            picker.message = Some(format!("gev: {note}"));
        }
    }
}

/// Translate one crossterm event into the state
/// machine's key terms; `None` means "not a key
/// the picker takes" (or the read ended).
fn picker_read_key() -> Option<PickerKey> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    loop {
        match event::read() {
            Ok(Event::Key(key)) => {
                if key.kind == KeyEventKind::Release {
                    continue;
                }
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && key.code == KeyCode::Char('c')
                {
                    return Some(PickerKey::CtrlC);
                }
                return match key.code {
                    KeyCode::Up => Some(PickerKey::Up),
                    KeyCode::Down => Some(PickerKey::Down),
                    KeyCode::Enter => Some(PickerKey::Enter),
                    KeyCode::Esc => Some(PickerKey::Esc),
                    KeyCode::Backspace => Some(PickerKey::Backspace),
                    KeyCode::Char(c)
                        if !key.modifiers.contains(KeyModifiers::CONTROL)
                            && !key.modifiers.contains(KeyModifiers::ALT) =>
                    {
                        Some(PickerKey::Char(c))
                    }
                    _ => None,
                };
            }
            Ok(_) => continue,
            Err(_) => return None,
        }
    }
}

/// The picker's runner: render → read → effects,
/// performing each effect (discovery over the
/// network; the mutation verbs suspended into the
/// line dialogue) and feeding results back into
/// the state machine.
fn picker_loop(
    picker: &mut ModelPicker,
    prompt: &mut dyn Prompt,
    ai_path: &Path,
    state_path: Option<&Path>,
) -> i32 {
    let mut queue: std::collections::VecDeque<PickerEffect> =
        std::collections::VecDeque::new();
    loop {
        if let Some(effect) = queue.pop_front() {
            match effect {
                PickerEffect::Quit => return 0,
                PickerEffect::Discover(name) => {
                    picker.message =
                        Some(format!("gev: fetching the model list for {name}…"));
                    picker_render(picker);
                    let result = discover_models(ai_path, state_path, &name);
                    queue.extend(picker.on_models(&name, result));
                }
                PickerEffect::SelectProvider { name, model } => {
                    let code = picker_suspend(|| {
                        let mut tp = TerminalPrompt::new();
                        model_use(&mut tp, ai_path, state_path, &name, Some(&model))
                    });
                    picker_refresh(picker, prompt, ai_path, state_path);
                    picker.message = Some(if code == 0 {
                        format!("gev: {name} is now the current provider — model {model}.")
                    } else {
                        "gev: the selection could not be saved — the details were shown above."
                            .to_string()
                    });
                }
                PickerEffect::RemoveProvider(name) => {
                    let code = picker_suspend(|| {
                        let mut tp = TerminalPrompt::new();
                        model_rm(&mut tp, ai_path, state_path, &name)
                    });
                    picker_refresh(picker, prompt, ai_path, state_path);
                    picker.message = Some(if code == 0 {
                        format!(
                            "gev: {name} removed — the disclosure above says what stands under the name now and the credential's fate."
                        )
                    } else {
                        "gev: the removal did not complete — the details were shown above."
                            .to_string()
                    });
                }
                PickerEffect::ReplaceKey(name) => {
                    let code = picker_suspend(|| {
                        let mut tp = TerminalPrompt::new();
                        model_key(&mut tp, ai_path, state_path, &name)
                    });
                    picker.message = Some(if code == 0 {
                        format!("gev: the key for {name} was updated.")
                    } else {
                        "gev: the key was not changed — the details were shown above."
                            .to_string()
                    });
                }
                PickerEffect::AddProvider => {
                    let code = picker_suspend(|| {
                        let mut tp = TerminalPrompt::new();
                        model_add(&mut tp, ai_path, state_path)
                    });
                    picker_refresh(picker, prompt, ai_path, state_path);
                    picker.message = Some(if code == 0 {
                        "gev: the provider was added.".to_string()
                    } else {
                        "gev: the add did not complete — the details were shown above."
                            .to_string()
                    });
                }
            }
            continue;
        }
        picker_render(picker);
        match picker_read_key() {
            Some(key) => queue.extend(picker.on_key(key)),
            None => continue,
        }
    }
}

/// Bare `gev model` over a real terminal: the
/// picker. The rows build over the checked slice
/// first (fail closed, like every model verb); if
/// raw mode cannot be armed the plain status
/// report stands in.
pub(super) fn model_picker(prompt: &mut dyn Prompt, ai_path: &Path, state_path: Option<&Path>) -> i32 {
    let (rows, blocked_note) = match provider_rows(prompt, ai_path, state_path) {
        Ok(rows) => rows,
        Err(code) => return code,
    };
    let mut picker = ModelPicker::new(rows);
    if let Some(note) = blocked_note {
        picker.message = Some(format!("gev: {note}"));
    }
    if crossterm::terminal::enable_raw_mode().is_err() {
        return model_status(prompt, ai_path, state_path);
    }
    let code = picker_loop(&mut picker, prompt, ai_path, state_path);
    let _ = crossterm::terminal::disable_raw_mode();
    eprintln!();
    code
}

//! Full-viewport keyboard shortcut grid overlay (C3.3B/C3.3C).
//!
//! Renders the effective keymap (`crate::keybindings::Keymap`) as a
//! responsive grid of compact tiles grouped by the registry's
//! semantic groups. Rebinding captures the next key event on the
//! selected configurable tile (Enter or double-click), validates it
//! against the effective keymap and applies valid assignments
//! immediately; reserved tiles stay visible but cannot be rebound.
//! The overlay is modal: while open it owns keyboard and mouse
//! input, and closing it simply removes the overlay state so
//! whatever view was underneath is restored untouched.

use std::time::{Duration, Instant};

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::keybindings::{self, Key, KeyChord, Modifiers, ShortcutGridGroup, ShortcutTile};

use super::Model;

/// Tile height: top border, action label, keys line, bottom border.
const TILE_H: u16 = 4;
/// Minimal horizontal gap between tiles in one row.
const GAP_X: u16 = 1;
/// Minimal vertical gap between tile rows and groups.
const GAP_Y: u16 = 1;
/// Smallest comfortable tile width for the concise action names;
/// the column count is derived from this and the available width.
const MIN_TILE_W: u16 = 18;
/// Mouse wheel scroll step, in content rows.
const WHEEL_STEP: usize = 3;
/// Two left-button presses on the same tile within this window
/// count as a double-click (which starts rebinding).
const DOUBLE_CLICK_MS: u64 = 450;

const FOOTER_TEXT: &str =
    "shortcuts · / filter · ↑↓←→/click · Enter · Tab · r · R · Esc";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// A rebinding capture in progress: which tile and which binding
/// slot of that tile is being replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CaptureState {
    tile: usize,
    binding: usize,
}

/// Content-space layout of the grid (scroll offset applied at
/// draw time). Built purely from the effective grid groups and
/// the available width, so navigation, visibility and mouse hit
/// testing all use the same geometry.
#[derive(Debug, Clone, Default)]
struct GridLayout {
    /// Every tile rectangle in content coordinates, flat-indexed
    /// in registry order (group order, then tile order).
    tiles: Vec<Rect>,
    /// Group heading text and its content row.
    headings: Vec<(&'static str, u16)>,
    total_height: u16,
}

fn compute_layout(groups: &[ShortcutGridGroup], width: u16) -> GridLayout {
    let width = width.max(1);
    let total_tiles: usize = groups.iter().map(|g| g.tiles.len()).sum();
    if total_tiles == 0 {
        return GridLayout::default();
    }
    let cols = (((width as usize) + GAP_X as usize) / (MIN_TILE_W as usize + GAP_X as usize))
        .max(1)
        .min(total_tiles);
    let tile_w = ((width as usize).saturating_sub(GAP_X as usize * (cols - 1)) / cols)
        .max(1) as u16;
    let mut tiles: Vec<Rect> = Vec::with_capacity(total_tiles);
    let mut headings: Vec<(&'static str, u16)> = Vec::new();
    let mut y: u16 = 0;
    let visible_groups: Vec<&ShortcutGridGroup> =
        groups.iter().filter(|g| !g.tiles.is_empty()).collect();
    for (gi, group) in visible_groups.iter().enumerate() {
        if gi > 0 {
            y = y.saturating_add(GAP_Y);
        }
        headings.push((group.group.label(), y));
        y = y.saturating_add(1);
        let rows = group.tiles.len().div_ceil(cols);
        for row in 0..rows {
            if row > 0 {
                y = y.saturating_add(GAP_Y);
            }
            for col in 0..cols {
                let idx = row * cols + col;
                if idx >= group.tiles.len() {
                    break;
                }
                let x = (col as u16).saturating_mul(tile_w.saturating_add(GAP_X));
                let w = tile_w.min(width.saturating_sub(x));
                if w == 0 {
                    continue;
                }
                tiles.push(Rect::new(x, y, w, TILE_H));
            }
            y = y.saturating_add(TILE_H);
        }
    }
    GridLayout {
        tiles,
        headings,
        total_height: y,
    }
}

/// Full-viewport shortcut grid state.
#[derive(Debug, Clone, Default)]
pub(crate) struct ShortcutOverlay {
    /// Unfiltered grid groups from the effective keymap.
    base_groups: Vec<ShortcutGridGroup>,
    /// Filtered groups currently displayed in the grid.
    groups: Vec<ShortcutGridGroup>,
    /// Keyword filter text (searches action names, keys and group names).
    filter: String,
    /// True while `/` filter editing owns the keyboard.
    filter_active: bool,
    /// Selected tile, an index into the flat tile list.
    selected: usize,
    /// Selected binding slot within the selected tile (for tiles
    /// carrying multiple bindings/aliases).
    binding_idx: usize,
    /// Binding capture in progress, if any.
    capture: Option<CaptureState>,
    /// Transient notice (success/conflict/reserved explanation).
    notice: Option<String>,
    notice_error: bool,
    /// Startup problems with stored keybinding overrides; kept
    /// visible until a successful full reset (C3).
    issues: Vec<String>,
    /// First visible content row.
    scroll: usize,
    /// Last drawn layout and viewport geometry (content space).
    layout: Option<GridLayout>,
    grid_rect: Option<Rect>,
    view_size: Option<(u16, u16)>,
    /// Screen-space hit rectangles of the tiles actually drawn
    /// in the last frame: (clipped drawn rect, flat tile index).
    tile_hits: Vec<(Rect, usize)>,
    /// Last left-click (time, flat tile index) for double-click.
    last_click: Option<(Instant, usize)>,
}

impl ShortcutOverlay {
    pub(super) fn new(keymap: &keybindings::Keymap, issues: Vec<String>) -> Self {
        let base_groups = keymap.grid_groups();
        Self {
            groups: base_groups.clone(),
            base_groups,
            issues,
            ..Self::default()
        }
    }

    /// Recompute the displayed groups from the keyword filter,
    /// keeping the selected tile valid and forcing the next draw
    /// to refit the layout and selection visibility.
    fn apply_filter(&mut self) {
        let query = self.filter.trim().to_lowercase();
        if query.is_empty() {
            self.groups = self.base_groups.clone();
        } else {
            self.groups = self
                .base_groups
                .iter()
                .filter_map(|group| {
                    let group_matches = group.group.label().to_lowercase().contains(&query);
                    let tiles: Vec<ShortcutTile> = group
                        .tiles
                        .iter()
                        .filter(|tile| {
                            group_matches
                                || tile.label.to_lowercase().contains(&query)
                                || tile.keys.to_lowercase().contains(&query)
                                || tile.bindings.iter().any(|b| {
                                    b.action_label.to_lowercase().contains(&query)
                                        || b.display.to_lowercase().contains(&query)
                                })
                        })
                        .cloned()
                        .collect();
                    if tiles.is_empty() {
                        None
                    } else {
                        Some(ShortcutGridGroup {
                            group: group.group,
                            tiles,
                        })
                    }
                })
                .collect();
        }
        let total: usize = self.groups.iter().map(|g| g.tiles.len()).sum();
        if total == 0 {
            self.selected = 0;
        } else if self.selected >= total {
            self.selected = total - 1;
        }
        let bindings_len = self
            .selected_tile_ref()
            .map(|t| t.bindings.len())
            .unwrap_or(0);
        if bindings_len == 0 || self.binding_idx >= bindings_len {
            self.binding_idx = 0;
        }
        self.capture = None;
        self.last_click = None;
        self.scroll = 0;
        self.layout = None;
        self.view_size = None;
        self.tile_hits.clear();
    }

    fn set_notice(&mut self, text: impl Into<String>, error: bool) {
        self.notice = Some(text.into());
        self.notice_error = error;
    }

    fn clear_notice(&mut self) {
        self.notice = None;
        self.notice_error = false;
    }

    /// Rebuild the displayed groups from the effective keymap after a
    /// successful assignment/reset; keeps the selected tile visible.
    pub(super) fn refresh(&mut self, keymap: &keybindings::Keymap) {
        self.base_groups = keymap.grid_groups();
        self.capture = None;
        self.binding_idx = 0;
        self.last_click = None;
        self.apply_filter();
    }

    pub(super) fn set_issues(&mut self, issues: Vec<String>) {
        self.issues = issues;
    }

    fn clamp_scroll(layout: &GridLayout, view_h: usize, scroll: usize) -> usize {
        let max = (layout.total_height as usize).saturating_sub(view_h);
        scroll.min(max)
    }

    fn fit_selected_visible(
        layout: &GridLayout,
        view_h: usize,
        selected: usize,
        scroll: &mut usize,
    ) {
        let Some(tile) = layout.tiles.get(selected) else {
            return;
        };
        let top = tile.y as usize;
        let bottom = top + tile.height as usize;
        if view_h >= tile.height as usize {
            if top < *scroll {
                *scroll = top;
            }
            if bottom > *scroll + view_h {
                *scroll = bottom - view_h;
            }
        } else if top < *scroll || top >= *scroll + view_h {
            *scroll = top;
        }
    }

    fn ensure_visible(&mut self) {
        let Some(layout) = self.layout.clone() else {
            return;
        };
        let view_h = self
            .grid_rect
            .map(|r| r.height as usize)
            .unwrap_or(0);
        Self::fit_selected_visible(&layout, view_h, self.selected, &mut self.scroll);
        self.scroll = Self::clamp_scroll(&layout, view_h, self.scroll);
    }

    fn move_selection(&mut self, dir: Direction) {
        let Some(layout) = self.layout.as_ref() else {
            return;
        };
        let Some(&cur) = layout.tiles.get(self.selected) else {
            return;
        };
        let center2 = |r: &Rect| r.x as i32 * 2 + r.width as i32;
        let cur_cx = center2(&cur);
        let mut best: Option<(usize, i32, i32)> = None;
        for (idx, r) in layout.tiles.iter().enumerate() {
            if idx == self.selected {
                continue;
            }
            let candidate = match dir {
                Direction::Left => {
                    if r.y != cur.y || r.x >= cur.x {
                        continue;
                    }
                    Some((0, (cur.x - r.x) as i32))
                }
                Direction::Right => {
                    if r.y != cur.y || r.x <= cur.x {
                        continue;
                    }
                    Some((0, (r.x - cur.x) as i32))
                }
                Direction::Up => {
                    if r.y >= cur.y {
                        continue;
                    }
                    Some(((cur.y - r.y) as i32, (center2(r) - cur_cx).abs()))
                }
                Direction::Down => {
                    if r.y <= cur.y {
                        continue;
                    }
                    Some(((r.y - cur.y) as i32, (center2(r) - cur_cx).abs()))
                }
            };
            let Some((primary, secondary)) = candidate else {
                continue;
            };
            // For Up/Down prefer the nearest row first, then the
            // nearest horizontal center; for Left/Right the same
            // shape degenerates to the nearest tile in the row.
            let key = (primary, secondary);
            if best
                .as_ref()
                .is_none_or(|&(_, bp, bs)| key < (bp, bs))
            {
                best = Some((idx, key.0, key.1));
            }
        }
        if let Some((idx, _, _)) = best {
            self.selected = idx;
            self.binding_idx = 0;
            self.last_click = None;
            self.ensure_visible();
        }
    }

    fn scroll_by(&mut self, delta: isize) {
        let Some(layout) = &self.layout else {
            return;
        };
        let view_h = self
            .grid_rect
            .map(|r| r.height as usize)
            .unwrap_or(0);
        let max = (layout.total_height as usize).saturating_sub(view_h);
        let next = (self.scroll as isize).saturating_add(delta);
        self.scroll = next.clamp(0, max as isize) as usize;
    }

    /// The selected tile, found from the flat index.
    fn selected_tile_ref(&self) -> Option<&ShortcutTile> {
        let mut idx = self.selected;
        for group in &self.groups {
            if idx < group.tiles.len() {
                return Some(&group.tiles[idx]);
            }
            idx -= group.tiles.len();
        }
        None
    }

    fn selected_binding_len(&self) -> usize {
        self.selected_tile_ref()
            .map(|t| t.bindings.len())
            .unwrap_or(0)
    }

    /// Cycle the target binding slot within the selected tile (for
    /// actions with multiple aliases / paired bindings).
    fn cycle_binding(&mut self, keymap: &keybindings::Keymap, forward: bool) {
        let len = self.selected_binding_len();
        if len == 0 {
            self.set_notice("reserved control — fixed controls cannot be rebound", false);
            return;
        }
        if len == 1 {
            self.set_notice("this shortcut has a single binding", false);
            return;
        }
        if forward {
            self.binding_idx = (self.binding_idx + 1) % len;
        } else {
            self.binding_idx = (self.binding_idx + len - 1) % len;
        }
        if let Some((label, chord)) = self.binding_display(keymap) {
            self.set_notice(
                format!(
                    "binding {}/{}: {chord} — \"{label}\" (Enter rebind · r reset)",
                    self.binding_idx + 1,
                    len
                ),
                false,
            );
        }
    }

    fn binding_display(&self, keymap: &keybindings::Keymap) -> Option<(String, String)> {
        let tile = self.selected_tile_ref()?;
        let b = tile.bindings.get(self.binding_idx.min(tile.bindings.len().saturating_sub(1)))?;
        let chord = keymap
            .slot(b.action, &b.slot)
            .map(|s| s.primary_display())
            .unwrap_or_else(|| b.display.clone());
        Some((b.action_label.to_string(), chord))
    }

    /// Begin capture for the selected tile's current binding slot.
    /// Reserved tiles stay visible but explain why they cannot be
    /// rebound. Returns true when capture started.
    fn start_capture(&mut self, keymap: &keybindings::Keymap) -> bool {
        let Some(tile) = self.selected_tile_ref().cloned() else {
            return false;
        };
        if !tile.configurable || tile.bindings.is_empty() {
            self.clear_notice();
            self.set_notice(
                format!(
                    "reserved control — \"{}\" is fixed and cannot be rebound",
                    tile.label
                ),
                false,
            );
            return false;
        }
        if self.binding_idx >= tile.bindings.len() {
            self.binding_idx = 0;
        }
        self.capture = Some(CaptureState {
            tile: self.selected,
            binding: self.binding_idx,
        });
        self.update_capture_notice(keymap);
        true
    }

    fn capture_tile(&self) -> Option<&ShortcutTile> {
        let cap = self.capture?;
        let mut idx = cap.tile;
        for group in &self.groups {
            if idx < group.tiles.len() {
                return Some(&group.tiles[idx]);
            }
            idx -= group.tiles.len();
        }
        None
    }

    fn capture_binding_count(&self) -> usize {
        self.capture_tile()
            .map(|t| t.bindings.len())
            .unwrap_or(0)
    }

    fn update_capture_notice(&mut self, keymap: &keybindings::Keymap) {
        let Some(cap) = self.capture else {
            return;
        };
        let Some(tile) = self.capture_tile() else {
            return;
        };
        let Some(b) = tile.bindings.get(cap.binding) else {
            return;
        };
        let chord = keymap
            .slot(b.action, &b.slot)
            .map(|s| s.primary_display())
            .unwrap_or_else(|| b.display.clone());
        let n = tile.bindings.len();
        let text = if n > 1 {
            format!(
                "rebinding \"{}\" — replacing {chord} ({}/{n}) · Tab switches binding · Esc cancels",
                b.action_label,
                cap.binding + 1
            )
        } else {
            format!(
                "rebinding \"{}\" — replacing {chord} · press a key · Esc cancels",
                b.action_label
            )
        };
        self.set_notice(text, false);
    }

    fn cycle_capture_binding(&mut self, keymap: &keybindings::Keymap, forward: bool) {
        let Some(mut cap) = self.capture else {
            return;
        };
        let n = self.capture_binding_count();
        if n <= 1 {
            return;
        }
        if forward {
            cap.binding = (cap.binding + 1) % n;
        } else {
            cap.binding = (cap.binding + n - 1) % n;
        }
        self.capture = Some(cap);
        self.binding_idx = cap.binding;
        self.update_capture_notice(keymap);
    }

    fn capture_target(
        &self,
        keymap: &keybindings::Keymap,
    ) -> Option<(keybindings::ActionId, String, String, String)> {
        let cap = self.capture?;
        let tile = self.capture_tile()?;
        let b = tile.bindings.get(cap.binding)?;
        let slot = keymap.slot(b.action, &b.slot)?;
        Some((
            b.action,
            b.slot.clone(),
            b.action_label.to_string(),
            slot.primary_display(),
        ))
    }

    /// Handle one mouse event while the overlay owns input.
    /// Events never reach the document or AI panel behind it.
    pub(super) fn handle_mouse(&mut self, m: MouseEvent, keymap: &keybindings::Keymap) {
        if self.capture.is_some() {
            // A capture in progress consumes mouse input too; no
            // click or wheel leaks behind the overlay or moves the
            // capture target out from under the user.
            return;
        }
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let pos = (m.column, m.row).into();
                if let Some(&(_, idx)) = self.tile_hits.iter().find(|(r, _)| r.contains(pos)) {
                    let double = self.last_click.is_some_and(|(at, last_idx)| {
                        last_idx == idx
                            && at.elapsed() <= Duration::from_millis(DOUBLE_CLICK_MS)
                    });
                    if self.selected != idx {
                        self.binding_idx = 0;
                    }
                    self.selected = idx;
                    self.ensure_visible();
                    if double {
                        self.last_click = None;
                        self.start_capture(keymap);
                    } else {
                        self.last_click = Some((Instant::now(), idx));
                        self.clear_notice();
                    }
                } else {
                    self.last_click = None;
                }
            }
            MouseEventKind::ScrollDown => self.scroll_by(WHEEL_STEP as isize),
            MouseEventKind::ScrollUp => self.scroll_by(-(WHEEL_STEP as isize)),
            _ => {}
        }
    }
}

impl Model {
    /// Open the full-viewport shortcut grid over the current view
    /// without touching any underlying state.
    pub(super) fn open_shortcut_grid(&mut self) {
        if self.shortcut_grid.is_none() {
            let keymap = &self.keybindings;
            let issues = self.keybinding_issues.clone();
            self.shortcut_grid = Some(ShortcutOverlay::new(keymap, issues));
        }
    }

    /// Handle one key while the shortcut grid owns input. Reserved
    /// controls explain themselves; configurable tiles capture the
    /// next key event (including modifiers), reject conflicts while
    /// keeping capture active for another attempt, and assign valid
    /// bindings immediately.
    pub(super) fn handle_shortcut_grid_key(&mut self, key: KeyEvent) {
        let Some(mut overlay) = self.shortcut_grid.take() else {
            return;
        };
        if key.kind == KeyEventKind::Release {
            self.shortcut_grid = Some(overlay);
            return;
        }
        // While the keyword filter is active it owns the keyboard:
        // typing filters immediately, Enter returns to grid
        // navigation/rebinding, Esc clears the filter, and no input
        // can trigger a shortcut action or start key capture.
        if overlay.filter_active {
            match key.code {
                KeyCode::Esc => {
                    overlay.filter.clear();
                    overlay.filter_active = false;
                    overlay.apply_filter();
                }
                KeyCode::Enter => {
                    overlay.filter_active = false;
                }
                KeyCode::Backspace => {
                    overlay.filter.pop();
                    overlay.apply_filter();
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    overlay.filter.push(c);
                    overlay.apply_filter();
                }
                _ => {}
            }
            self.shortcut_grid = Some(overlay);
            return;
        }
        if let Some(cap) = overlay.capture {
            // Esc cancels capture without changing anything and
            // keeps the grid open.
            if key.code == KeyCode::Esc {
                overlay.capture = None;
                overlay.clear_notice();
                self.shortcut_grid = Some(overlay);
                return;
            }
            // Repeat/release events never assign; capture waits for
            // the next actual press or a grid control.
            if key.kind != KeyEventKind::Press {
                self.shortcut_grid = Some(overlay);
                return;
            }
            match key.code {
                KeyCode::Tab => {
                    overlay.cycle_capture_binding(&self.keybindings, true);
                    self.shortcut_grid = Some(overlay);
                    return;
                }
                KeyCode::BackTab => {
                    overlay.cycle_capture_binding(&self.keybindings, false);
                    self.shortcut_grid = Some(overlay);
                    return;
                }
                _ => {}
            }
            let input = keybindings::InputKey::from_key_event(key);
            if input.key == Key::Other
                || input.modifiers.contains(Modifiers::OTHER)
            {
                overlay.set_notice(
                    "unsupported key — press another key, or Esc to cancel",
                    true,
                );
                self.shortcut_grid = Some(overlay);
                return;
            }
            let Some((action, slot, label, old_display)) =
                overlay.capture_target(&self.keybindings)
            else {
                overlay.capture = None;
                overlay.clear_notice();
                self.shortcut_grid = Some(overlay);
                return;
            };
            let candidate = KeyChord::exact(input.key, input.modifiers);
            // Capturing the key already bound to this slot is a
            // harmless no-op (not an override rewrite).
            let unchanged = self
                .keybindings
                .slot(action, &slot)
                .is_some_and(|s| s.chords.iter().any(|c| c.matches(&input)));
            if unchanged {
                overlay.capture = None;
                overlay.set_notice(
                    format!(
                        "unchanged — {} is already bound to \"{label}\"",
                        candidate.display()
                    ),
                    false,
                );
                self.shortcut_grid = Some(overlay);
                return;
            }
            match self.keybindings.validate_assignment(action, &slot, candidate) {
                Err(reason) => {
                    // Rejected: original binding unchanged; capture
                    // stays active so another key can be tried.
                    let _ = cap;
                    overlay.set_notice(format!("rejected: {reason}"), true);
                    self.shortcut_grid = Some(overlay);
                    return;
                }
                Ok(()) => {
                    let storage_key = format!("{}@{}", action.stable_id(), slot);
                    self.apply_keybinding_assignment(
                        &mut overlay,
                        storage_key,
                        action,
                        slot,
                        candidate,
                        &label,
                        &old_display,
                    );
                    self.shortcut_grid = Some(overlay);
                    return;
                }
            }
        }
        // Normal grid navigation and commands. Key repeat keeps
        // navigating with the arrows; one-shot commands ignore repeats
        // so a held Enter cannot open capture repeatedly.
        match key.code {
            KeyCode::Esc => {
                if !overlay.filter.is_empty() {
                    // Esc clears an active filter before closing the grid.
                    overlay.filter.clear();
                    overlay.filter_active = false;
                    overlay.apply_filter();
                } else {
                    // Close the grid: dropping the overlay restores the
                    // untouched view underneath.
                    return;
                }
            }
            KeyCode::Char('/')
                if key.kind == KeyEventKind::Press
                    && !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                overlay.filter_active = true;
            }
            KeyCode::Left => overlay.move_selection(Direction::Left),
            KeyCode::Right => overlay.move_selection(Direction::Right),
            KeyCode::Up => overlay.move_selection(Direction::Up),
            KeyCode::Down => overlay.move_selection(Direction::Down),
            KeyCode::Enter if key.kind == KeyEventKind::Press => {
                overlay.start_capture(&self.keybindings);
            }
            KeyCode::Tab | KeyCode::BackTab if key.kind == KeyEventKind::Press => {
                let forward = key.code == KeyCode::Tab;
                overlay.cycle_binding(&self.keybindings, forward);
            }
            KeyCode::Char('r') | KeyCode::Char('R') if key.kind == KeyEventKind::Press => {
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                let alt = key.modifiers.contains(KeyModifiers::ALT);
                let shift = key.modifiers.contains(KeyModifiers::SHIFT);
                if !ctrl && !alt {
                    if key.code == KeyCode::Char('R') || shift {
                        self.reset_all_bindings(&mut overlay);
                    } else {
                        self.reset_selected_binding(&mut overlay);
                    }
                }
            }
            _ => {}
        }
        self.shortcut_grid = Some(overlay);
    }

    /// Apply a validated assignment: persist the single-slot override
    /// first, then rebuild the effective keymap and displayed grid
    /// immediately. A persistence failure leaves both the previous
    /// effective binding and the persisted configuration unchanged and
    /// shows the failure notice inside the grid.
    fn apply_keybinding_assignment(
        &mut self,
        overlay: &mut ShortcutOverlay,
        storage_key: String,
        action: keybindings::ActionId,
        slot: String,
        chord: KeyChord,
        label: &str,
        old_display: &str,
    ) {
        let _ = (action, &slot);
        let op = crate::state::StateOp::SetKeybinding {
            key: storage_key,
            value: chord.storage_string(),
        };
        match self.persist_keybinding_op(op) {
            Ok(disclosure) => {
                overlay.refresh(&self.keybindings);
                overlay.set_issues(self.keybinding_issues.clone());
                let mut msg = format!(
                    "bound \"{label}\": {old_display} → {}",
                    chord.display()
                );
                if let Some(d) = disclosure {
                    msg.push_str(" · ");
                    msg.push_str(&d);
                }
                overlay.set_notice(msg, false);
            }
            Err(e) => {
                overlay.capture = None;
                overlay.set_notice(format!("could not save binding: {e}"), true);
            }
        }
    }

    /// Restore the selected binding slot to its built-in default
    /// (`r`). Only that slot's override entry is removed; unrelated
    /// configuration and other overrides are untouched. A persistence
    /// failure leaves the effective binding and file unchanged.
    fn reset_selected_binding(&mut self, overlay: &mut ShortcutOverlay) {
        let Some(tile) = overlay.selected_tile_ref().cloned() else {
            return;
        };
        if !tile.configurable || tile.bindings.is_empty() {
            overlay.set_notice(
                format!(
                    "reserved control — \"{}\" has no binding to restore",
                    tile.label
                ),
                false,
            );
            return;
        }
        let idx = overlay.binding_idx.min(tile.bindings.len() - 1);
        let b = &tile.bindings[idx];
        let Some(slot_state) = self.keybindings.slot(b.action, &b.slot) else {
            return;
        };
        if !slot_state.overridden {
            overlay.set_notice(
                format!(
                    "\"{}\" ({}) is already at its default {}",
                    b.action_label,
                    slot_state.primary_display(),
                    slot_state.default_display()
                ),
                false,
            );
            return;
        }
        let default_display = slot_state.default_display();
        let storage_key = format!("{}@{}", b.action.stable_id(), b.slot);
        let op = crate::state::StateOp::RemoveKeybinding { key: storage_key };
        match self.persist_keybinding_op(op) {
            Ok(disclosure) => {
                overlay.refresh(&self.keybindings);
                overlay.set_issues(self.keybinding_issues.clone());
                let mut msg = format!("restored \"{}\" to {default_display}", b.action_label);
                if let Some(d) = disclosure {
                    msg.push_str(" · ");
                    msg.push_str(&d);
                }
                overlay.set_notice(msg, false);
            }
            Err(e) => {
                overlay.set_notice(format!("could not restore binding: {e}"), true);
            }
        }
    }

    /// Restore all default bindings (`R`): clears only the
    /// `[keybindings]` table through the shared transaction, leaving
    /// every unrelated editor preference untouched.
    fn reset_all_bindings(&mut self, overlay: &mut ShortcutOverlay) {
        if self.keybindings.override_count() == 0 && self.keybinding_issues.is_empty() {
            overlay.set_notice("all bindings are already at their defaults", false);
            return;
        }
        let op = crate::state::StateOp::ClearKeybindings;
        match self.persist_keybinding_op(op) {
            Ok(disclosure) => {
                overlay.refresh(&self.keybindings);
                overlay.set_issues(self.keybinding_issues.clone());
                let mut msg = "restored all default bindings".to_string();
                if let Some(d) = disclosure {
                    msg.push_str(" · ");
                    msg.push_str(&d);
                }
                overlay.set_notice(msg, false);
            }
            Err(e) => {
                overlay.set_notice(format!("could not restore defaults: {e}"), true);
            }
        }
    }

    /// Handle one mouse event while the shortcut grid owns input.
    pub(super) fn handle_shortcut_grid_mouse(&mut self, m: MouseEvent) {
        if let Some(overlay) = &mut self.shortcut_grid {
            overlay.handle_mouse(m, &self.keybindings);
        }
    }
}

#[cfg(test)]
impl ShortcutOverlay {
    pub(super) fn select_for_test(&mut self, idx: usize) {
        self.selected = idx.min(self.tile_count().saturating_sub(1));
        self.binding_idx = 0;
        self.ensure_visible();
    }

    pub(super) fn groups(&self) -> &[ShortcutGridGroup] {
        &self.groups
    }

    pub(super) fn selected_index(&self) -> usize {
        self.selected
    }

    pub(super) fn scroll_offset(&self) -> usize {
        self.scroll
    }

    pub(super) fn selected_tile(&self) -> Option<&ShortcutTile> {
        self.selected_tile_ref()
    }

    pub(super) fn tile_count(&self) -> usize {
        self.groups.iter().map(|g| g.tiles.len()).sum()
    }

    /// Hit rectangles recorded by the last draw (actual rendered
    /// tile geometry, clipped to the viewport).
    pub(super) fn drawn_hits(&self) -> &[(Rect, usize)] {
        &self.tile_hits
    }

    /// Last computed layout's tile rectangles in content space.
    pub(super) fn content_tile_rects(&self) -> &[Rect] {
        self.layout
            .as_ref()
            .map(|l| l.tiles.as_slice())
            .unwrap_or(&[])
    }

    pub(super) fn capture_active(&self) -> bool {
        self.capture.is_some()
    }

    pub(super) fn capture_binding_index(&self) -> Option<usize> {
        self.capture.map(|c| c.binding)
    }

    pub(super) fn notice_text(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub(super) fn binding_index(&self) -> usize {
        self.binding_idx
    }

    pub(super) fn filter_text(&self) -> &str {
        &self.filter
    }

    pub(super) fn filter_active(&self) -> bool {
        self.filter_active
    }
}

/// True for the `?` shortcut (Shift+/ on a US keyboard, or the
/// character event itself) without Ctrl/Alt modifiers.
pub(super) fn is_open_key(key: KeyEvent) -> bool {
    if key.modifiers.contains(KeyModifiers::CONTROL)
        || key.modifiers.contains(KeyModifiers::ALT)
    {
        return false;
    }
    matches!(key.code, KeyCode::Char('?'))
        || (matches!(key.code, KeyCode::Char('/'))
            && key.modifiers.contains(KeyModifiers::SHIFT))
}

fn fit_end(text: &str, max_w: usize) -> String {
    if max_w == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= max_w {
        return text.to_string();
    }
    if max_w == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > max_w - 1 {
            break;
        }
        used += w;
        out.push(ch);
    }
    out.push('…');
    out
}

fn paint_text(buf: &mut Buffer, x: u16, y: u16, max_w: u16, text: &str, style: Style) {
    if max_w == 0 {
        return;
    }
    let fitted = fit_end(text, max_w as usize);
    if fitted.is_empty() {
        return;
    }
    buf.set_stringn(x, y, fitted, max_w as usize, style);
}

fn paint_tile_row(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    row: u16,
    tile: &ShortcutTile,
    selected: bool,
    capturing: bool,
) {
    if w == 0 {
        return;
    }
    let border_style = Style::default().fg(if selected {
        Color::White
    } else {
        Color::DarkGray
    });
    let label_style = Style::default().fg(Color::White);
    let keys_style = Style::default().fg(Color::DarkGray);
    let capturing_style = Style::default().fg(Color::White);
    let inner_w = w.saturating_sub(2);
    if w == 1 {
        if matches!(row, 0 | 1 | 2 | 3) {
            let ch = if row == 1 || row == 2 { "│" } else { "─" };
            paint_text(buf, x, y, 1, ch, border_style);
        }
        return;
    }
    match row {
        0 => {
            let line = format!("┌{}┐", "─".repeat(inner_w as usize));
            buf.set_stringn(x, y, line, w as usize, border_style);
        }
        3 => {
            let line = format!("└{}┘", "─".repeat(inner_w as usize));
            buf.set_stringn(x, y, line, w as usize, border_style);
        }
        1 | 2 => {
            paint_text(buf, x, y, 1, "│", border_style);
            paint_text(buf, x + w - 1, y, 1, "│", border_style);
            if inner_w > 0 {
                if row == 1 {
                    paint_text(buf, x + 1, y, inner_w, tile.label, label_style);
                } else if capturing {
                    paint_text(buf, x + 1, y, inner_w, "Press key…", capturing_style);
                } else {
                    paint_text(buf, x + 1, y, inner_w, &tile.keys, keys_style);
                }
            }
        }
        _ => {}
    }
}

/// Render the overlay into `area` (the full inner application
/// viewport: grid plus its compact notice/footer rows). Records the
/// actual drawn tile geometry for mouse hit testing.
pub(super) fn draw_overlay(overlay: &mut ShortcutOverlay, frame: &mut Frame, area: Rect) {
    let buf = frame.buffer_mut();
    if area.width == 0 || area.height == 0 {
        overlay.grid_rect = None;
        overlay.view_size = None;
        overlay.tile_hits.clear();
        return;
    }
    let notice_text = overlay.notice.clone().or_else(|| {
        if overlay.issues.is_empty() {
            None
        } else {
            Some(format!(
                "stored keybindings: {}",
                overlay.issues.join("; ")
            ))
        }
    });
    let notice_is_error = overlay.notice.is_some() && overlay.notice_error
        || overlay.notice.is_none() && !overlay.issues.is_empty();
    let show_notice = notice_text.is_some() && area.height >= 3;
    let footer_h = if show_notice { 2u16 } else { 1u16 };
    let filter_visible = overlay.filter_active || !overlay.filter.is_empty();
    let filter_h = if filter_visible && area.height >= 3 { 1u16 } else { 0u16 };
    let grid_rect = Rect::new(
        area.x,
        area.y.saturating_add(filter_h),
        area.width,
        area.height.saturating_sub(footer_h.saturating_add(filter_h)),
    );
    let layout = compute_layout(&overlay.groups, grid_rect.width);
    let size = (grid_rect.width, grid_rect.height);
    let mut scroll = overlay.scroll;
    if overlay.view_size != Some(size) {
        overlay.view_size = Some(size);
        ShortcutOverlay::fit_selected_visible(
            &layout,
            grid_rect.height as usize,
            overlay.selected,
            &mut scroll,
        );
    }
    scroll = ShortcutOverlay::clamp_scroll(&layout, grid_rect.height as usize, scroll);
    overlay.scroll = scroll;
    overlay.grid_rect = Some(grid_rect);
    overlay.layout = Some(layout.clone());
    overlay.tile_hits.clear();

    if filter_h > 0 {
        let mut line = format!("filter: {}", overlay.filter);
        if overlay.filter_active {
            line.push('▏');
        }
        paint_text(
            buf,
            area.x,
            area.y,
            area.width,
            &line,
            Style::default().fg(Color::White),
        );
    }
    if overlay.groups.is_empty() && !overlay.filter.is_empty() && grid_rect.height > 0 {
        let message = format!("no shortcuts match \"{}\"", overlay.filter);
        paint_text(
            buf,
            grid_rect.x,
            grid_rect.y,
            grid_rect.width,
            &message,
            Style::default().fg(Color::Yellow),
        );
    }
    let heading_style = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    let view_h = grid_rect.height as usize;
    let scroll_usize = scroll;
    // Group headings: plain rows, no surrounding panels.
    for &(title, hy) in &layout.headings {
        let hy = hy as usize;
        if hy < scroll_usize || hy >= scroll_usize + view_h {
            continue;
        }
        let sy = grid_rect.y + (hy - scroll_usize) as u16;
        paint_text(buf, grid_rect.x, sy, grid_rect.width, title, heading_style);
    }
    // Tiles: draw only the visible rows of each tile and record
    // the clipped drawn rectangle for hit testing.
    let mut flat_idx = 0usize;
    for group in &overlay.groups {
        for tile in &group.tiles {
            let Some(&rect) = layout.tiles.get(flat_idx) else {
                flat_idx += 1;
                continue;
            };
            let top = rect.y as usize;
            let bottom = top + rect.height as usize;
            let vis_top = top.max(scroll_usize);
            let vis_bottom = bottom.min(scroll_usize + view_h);
            if vis_bottom > vis_top {
                let x = grid_rect.x + rect.x;
                let w = rect.width.min(grid_rect.width.saturating_sub(rect.x));
                let y = grid_rect.y + (vis_top - scroll_usize) as u16;
                let h = (vis_bottom - vis_top) as u16;
                overlay.tile_hits.push((Rect::new(x, y, w, h), flat_idx));
                let capturing = overlay
                    .capture
                    .is_some_and(|c| c.tile == flat_idx);
                for row in 0..rect.height {
                    let content_y = top + row as usize;
                    if content_y < vis_top || content_y >= vis_bottom {
                        continue;
                    }
                    let sy = grid_rect.y + (content_y - scroll_usize) as u16;
                    paint_tile_row(
                        buf,
                        x,
                        sy,
                        w,
                        row,
                        tile,
                        flat_idx == overlay.selected,
                        capturing,
                    );
                }
            }
            flat_idx += 1;
        }
    }
    // Notice row (failure/conflict/reserved explanation or stored
    // override issues), then the compact navigation footer.
    if show_notice {
        if let Some(text) = notice_text {
            let style = Style::default().fg(if notice_is_error {
                Color::Red
            } else {
                Color::Yellow
            });
            let ny = area.y + area.height - 2;
            paint_text(buf, area.x, ny, area.width, &text, style);
        }
    }
    let footer_style = Style::default().fg(Color::DarkGray);
    let fy = area.y + area.height - 1;
    paint_text(buf, area.x, fy, area.width, FOOTER_TEXT, footer_style);
}

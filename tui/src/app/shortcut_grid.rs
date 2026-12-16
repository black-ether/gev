//! Full-viewport keyboard shortcut grid overlay (C3.3B).
//!
//! Presentation and navigation only: the overlay renders the
//! keybinding registry (`crate::keybindings::grid_groups`) as a
//! responsive grid of compact tiles grouped by the registry's
//! semantic groups. Rebinding and key capture belong to C3.3C.
//! The overlay is modal: while open it owns keyboard and mouse
//! input, and closing it simply removes the overlay state so
//! whatever view was underneath (document, ask panel, settings,
//! edit session) is restored untouched.

use crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::keybindings::{self, ShortcutGridGroup, ShortcutTile};

use super::Model;

/// Tile height: top border, action label, keys line, bottom border.
const TILE_H: u16 = 4;
/// Minimal horizontal gap between tiles in one row.
const GAP_X: u16 = 1;
/// Smallest comfortable tile width; the column count is derived
/// from this and the available width.
const MIN_TILE_W: u16 = 24;
/// Mouse wheel scroll step, in content rows.
const WHEEL_STEP: usize = 3;

const FOOTER_TEXT: &str = "shortcuts · ←↑↓→ select · click · wheel · Esc close";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Content-space layout of the grid (scroll offset applied at
/// draw time). Built purely from the registry groups and the
/// available width, so navigation, visibility and mouse hit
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
    for group in groups {
        if group.tiles.is_empty() {
            continue;
        }
        headings.push((group.group.label(), y));
        y = y.saturating_add(1);
        let rows = group.tiles.len().div_ceil(cols);
        for row in 0..rows {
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
    groups: Vec<ShortcutGridGroup>,
    /// Selected tile, an index into the flat tile list.
    selected: usize,
    /// First visible content row.
    scroll: usize,
    /// Last drawn layout and viewport geometry (content space).
    layout: Option<GridLayout>,
    grid_rect: Option<Rect>,
    view_size: Option<(u16, u16)>,
    /// Screen-space hit rectangles of the tiles actually drawn
    /// in the last frame: (clipped drawn rect, flat tile index).
    tile_hits: Vec<(Rect, usize)>,
}

impl ShortcutOverlay {
    pub(super) fn new(keymap: &keybindings::Keymap) -> Self {
        Self {
            groups: keymap.grid_groups(),
            ..Self::default()
        }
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

    /// Handle one key while the overlay owns input. Returns true
    /// when the overlay should close (Esc).
    pub(super) fn handle_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc => return true,
            KeyCode::Left => self.move_selection(Direction::Left),
            KeyCode::Right => self.move_selection(Direction::Right),
            KeyCode::Up => self.move_selection(Direction::Up),
            KeyCode::Down => self.move_selection(Direction::Down),
            _ => {}
        }
        false
    }

    /// Handle one mouse event while the overlay owns input.
    /// Events never reach the document or AI panel behind it.
    pub(super) fn handle_mouse(&mut self, m: MouseEvent) {
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let pos = (m.column, m.row).into();
                if let Some(&(_, idx)) = self.tile_hits.iter().find(|(r, _)| r.contains(pos)) {
                    self.selected = idx;
                    self.ensure_visible();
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
            self.shortcut_grid = Some(ShortcutOverlay::new(keymap));
        }
    }

    /// Handle one key while the shortcut grid owns input.
    pub(super) fn handle_shortcut_grid_key(&mut self, key: KeyEvent) {
        if let Some(overlay) = &mut self.shortcut_grid {
            if overlay.handle_key(key) {
                self.shortcut_grid = None;
            }
        }
    }

    /// Handle one mouse event while the shortcut grid owns input.
    pub(super) fn handle_shortcut_grid_mouse(&mut self, m: MouseEvent) {
        if let Some(overlay) = &mut self.shortcut_grid {
            overlay.handle_mouse(m);
        }
    }
}

#[cfg(test)]
impl ShortcutOverlay {
    pub(super) fn select_for_test(&mut self, idx: usize) {
        self.selected = idx.min(self.tile_count().saturating_sub(1));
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
        let mut idx = self.selected;
        for group in &self.groups {
            if idx < group.tiles.len() {
                return Some(&group.tiles[idx]);
            }
            idx -= group.tiles.len();
        }
        None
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
    let keys_style = Style::default().fg(Color::Gray);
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
                } else {
                    let keys = if tile.configurable {
                        format!("{} · {}", tile.keys, tile.context)
                    } else {
                        format!("fixed · {} · {}", tile.keys, tile.context)
                    };
                    paint_text(buf, x + 1, y, inner_w, &keys, keys_style);
                }
            }
        }
        _ => {}
    }
}

/// Render the overlay into `area` (the full inner application
/// viewport: grid plus its own compact footer). Records the
/// actual drawn tile geometry for mouse hit testing.
pub(super) fn draw_overlay(overlay: &mut ShortcutOverlay, frame: &mut Frame, area: Rect) {
    let buf = frame.buffer_mut();
    if area.width == 0 || area.height == 0 {
        overlay.grid_rect = None;
        overlay.view_size = None;
        overlay.tile_hits.clear();
        return;
    }
    let footer_h = 1u16;
    let grid_rect = Rect::new(
        area.x,
        area.y,
        area.width,
        area.height.saturating_sub(footer_h),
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
                overlay.tile_hits.push((
                    Rect::new(x, y, w, h),
                    flat_idx,
                ));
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
                    );
                }
            }
            flat_idx += 1;
        }
    }
    // Compact navigation footer.
    let footer_style = Style::default().fg(Color::DarkGray);
    let fy = area.y + area.height - 1;
    paint_text(buf, area.x, fy, area.width, FOOTER_TEXT, footer_style);
}

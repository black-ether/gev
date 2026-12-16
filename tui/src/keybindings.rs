//! The editor's shared keybinding registry (C3.3A).
//!
//! This module is the single source of truth for the ordinary
//! configurable application shortcuts: dispatch resolves key
//! events against `BINDINGS`, and the full-viewport shortcut
//! grid (C3.3B) renders from the same table. Fixed modal controls
//! and fundamental text-entry behaviour stay in their owning
//! handlers; they are recorded here as reserved metadata only so
//! the grid can describe them without pretending they are
//! rebindable.
//!
//! Deliberately UI-independent: no Ratatui rendering, no AI
//! transport, no profile or configuration persistence, no new
//! crate or dependency. Future checkpoints consume the same
//! stable action ids, contexts and default bindings for a
//! shortcut grid and configurable overrides.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// A keyboard key, in the registry's own representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Esc,
    Tab,
    BackTab,
    Backspace,
    Delete,
    /// Any key the registry does not model; matches nothing.
    Other,
}

impl Key {
    /// Stable short token for slot ids and stored override values.
    /// Character keys keep their exact case; a space is `space`.
    pub fn storage_token(self) -> String {
        match self {
            Key::Char(' ') => "space".to_string(),
            Key::Char(c) => c.to_string(),
            Key::Up => "up".to_string(),
            Key::Down => "down".to_string(),
            Key::Left => "left".to_string(),
            Key::Right => "right".to_string(),
            Key::PageUp => "pageup".to_string(),
            Key::PageDown => "pagedown".to_string(),
            Key::Home => "home".to_string(),
            Key::End => "end".to_string(),
            Key::Enter => "enter".to_string(),
            Key::Esc => "esc".to_string(),
            Key::Tab => "tab".to_string(),
            Key::BackTab => "backtab".to_string(),
            Key::Backspace => "backspace".to_string(),
            Key::Delete => "delete".to_string(),
            Key::Other => "?".to_string(),
        }
    }
}

/// Modifier bits the registry distinguishes. `OTHER` records
/// modifiers outside Ctrl/Alt/Shift so an exact match stays
/// exact; it is never displayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Modifiers(u8);

impl Modifiers {
    pub const NONE: Self = Self(0);
    pub const CONTROL: Self = Self(1);
    pub const ALT: Self = Self(2);
    pub const SHIFT: Self = Self(4);
    pub(crate) const OTHER: Self = Self(8);

    pub const fn plus(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }

    const fn count(self) -> u16 {
        self.0.count_ones() as u16
    }

    const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// How a chord compares the event's modifiers against the
/// chord's own modifiers. The existing handlers used all four
/// shapes; preserving them keeps every modifier combination
/// behaving exactly as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifierMatch {
    /// Ignore modifiers (the historical `match key.code` arms).
    Any,
    /// Modifiers must equal the chord's modifiers exactly
    /// (the historical `modifiers == ALT` arm).
    Exact(Modifiers),
    /// Every chord modifier must be present (the historical
    /// `modifiers.contains(CONTROL)` arms).
    Contains(Modifiers),
    /// None of the chord's forbidden modifiers may be present
    /// (the historical `!CONTROL` arms).
    Without(Modifiers),
}

/// One keyboard chord: key plus modifier matching rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyChord {
    pub key: Key,
    pub modifiers: Modifiers,
    pub matching: ModifierMatch,
}

impl KeyChord {
    pub const fn plain(key: Key) -> Self {
        Self {
            key,
            modifiers: Modifiers::NONE,
            matching: ModifierMatch::Any,
        }
    }

    pub const fn contains(key: Key, modifiers: Modifiers) -> Self {
        Self {
            key,
            modifiers,
            matching: ModifierMatch::Contains(modifiers),
        }
    }

    pub const fn exact(key: Key, modifiers: Modifiers) -> Self {
        Self {
            key,
            modifiers,
            matching: ModifierMatch::Exact(modifiers),
        }
    }

    pub const fn without(key: Key, modifiers: Modifiers) -> Self {
        Self {
            key,
            modifiers,
            matching: ModifierMatch::Without(modifiers),
        }
    }

    /// True when an event with exactly these modifier bits would match.
    /// Used by conflict detection to compare actual matching semantics
    /// (any/contains/without/exact) instead of serialized strings.
    fn matches_modifier_bits(&self, bits: u8) -> bool {
        match self.matching {
            ModifierMatch::Any => true,
            ModifierMatch::Exact(m) => bits == m.0,
            ModifierMatch::Contains(m) => bits & m.0 == m.0,
            ModifierMatch::Without(m) => bits & m.0 == 0,
        }
    }

    pub(crate) fn matches(&self, input: &InputKey) -> bool {
        self.key == input.key && self.matches_modifier_bits(input.modifiers.0)
    }

    /// More specific matches win regardless of table order:
    /// exact > contains (more required bits first) > without > any.
    fn specificity(&self) -> u16 {
        match self.matching {
            ModifierMatch::Exact(m) => 300 + m.count(),
            ModifierMatch::Contains(m) => 200 + m.count(),
            ModifierMatch::Without(m) => 100 + m.count(),
            ModifierMatch::Any => 0,
        }
    }

    fn active_modifiers(&self) -> Modifiers {
        match self.matching {
            ModifierMatch::Exact(m) | ModifierMatch::Contains(m) => m,
            ModifierMatch::Any | ModifierMatch::Without(_) => Modifiers::NONE,
        }
    }

    fn storage_modifier_prefix(&self) -> String {
        let active = self.active_modifiers();
        let mut out = String::new();
        if active.contains(Modifiers::CONTROL) {
            out.push_str("ctrl+");
        }
        if active.contains(Modifiers::ALT) {
            out.push_str("alt+");
        }
        if active.contains(Modifiers::SHIFT) {
            out.push_str("shift+");
        }
        out
    }

    /// Canonical storage form of this chord (exact modifiers included).
    /// Used for override values and for deriving default slot ids.
    pub fn storage_string(&self) -> String {
        format!("{}{}", self.storage_modifier_prefix(), self.key.storage_token())
    }

    fn write_modifiers(&self, out: &mut String) {
        let active = self.active_modifiers();
        if active.contains(Modifiers::CONTROL) {
            out.push_str("Ctrl+");
        }
        if active.contains(Modifiers::ALT) {
            out.push_str("Alt+");
        }
        if active.contains(Modifiers::SHIFT) {
            out.push_str("Shift+");
        }
    }

    /// Display text for the shortcut reference.
    pub fn display(&self) -> String {
        let mut out = String::new();
        self.write_modifiers(&mut out);
        let active = self.active_modifiers();
        match self.key {
            Key::Char(' ') => out.push_str("Space"),
            Key::Char(c) if !active.is_empty() => out.push(c.to_ascii_uppercase()),
            Key::Char(c) => out.push(c),
            Key::Up => out.push('↑'),
            Key::Down => out.push('↓'),
            Key::Left => out.push('←'),
            Key::Right => out.push('→'),
            Key::PageUp => out.push_str("PgUp"),
            Key::PageDown => out.push_str("PgDn"),
            Key::Home => out.push_str("Home"),
            Key::End => out.push_str("End"),
            Key::Enter => out.push_str("Enter"),
            Key::Esc => out.push_str("Esc"),
            Key::Tab => out.push_str("Tab"),
            Key::BackTab => out.push_str("BackTab"),
            Key::Backspace => out.push_str("Backspace"),
            Key::Delete => out.push_str("Delete"),
            Key::Other => out.push('?'),
        }
        out
    }
}

impl std::fmt::Display for KeyChord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.display())
    }
}

/// A keyboard event in the registry's own representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputKey {
    pub key: Key,
    pub modifiers: Modifiers,
}

impl InputKey {
    pub const fn new(key: Key, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }

    /// Convert the terminal event into the registry's typed
    /// representation. Unknown keys map to `Key::Other` (no match).
    pub fn from_key_event(event: KeyEvent) -> Self {
        let key = match event.code {
            KeyCode::Char(c) => Key::Char(c),
            KeyCode::Up => Key::Up,
            KeyCode::Down => Key::Down,
            KeyCode::Left => Key::Left,
            KeyCode::Right => Key::Right,
            KeyCode::PageUp => Key::PageUp,
            KeyCode::PageDown => Key::PageDown,
            KeyCode::Home => Key::Home,
            KeyCode::End => Key::End,
            KeyCode::Enter => Key::Enter,
            KeyCode::Esc => Key::Esc,
            KeyCode::Tab => Key::Tab,
            KeyCode::BackTab => Key::BackTab,
            KeyCode::Backspace => Key::Backspace,
            KeyCode::Delete => Key::Delete,
            _ => Key::Other,
        };
        let mut modifiers = Modifiers::NONE;
        if event.modifiers.contains(KeyModifiers::CONTROL) {
            modifiers = modifiers.plus(Modifiers::CONTROL);
        }
        if event.modifiers.contains(KeyModifiers::ALT) {
            modifiers = modifiers.plus(Modifiers::ALT);
        }
        if event.modifiers.contains(KeyModifiers::SHIFT) {
            modifiers = modifiers.plus(Modifiers::SHIFT);
        }
        let known = KeyModifiers::CONTROL.bits()
            | KeyModifiers::ALT.bits()
            | KeyModifiers::SHIFT.bits();
        if event.modifiers.bits() & !known != 0 {
            modifiers = modifiers.plus(Modifiers::OTHER);
        }
        Self { key, modifiers }
    }
}

/// One default chord of a binding. `reference` is false for
/// match-only aliases: folded terminal shapes (for example an
/// uppercase `C` with CONTROL for Ctrl+C) that must keep
/// working but should not appear as separate reference rows.
/// Aliases carry the slot id of their shown chord so an override
/// of that slot replaces the alias with it; shown chords derive
/// their slot id from their own canonical chord storage form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultChord {
    pub chord: KeyChord,
    pub reference: bool,
    pub slot: &'static str,
}

impl DefaultChord {
    pub const fn shown(chord: KeyChord) -> Self {
        Self {
            chord,
            reference: true,
            slot: "",
        }
    }

    pub const fn alias(slot: &'static str, chord: KeyChord) -> Self {
        Self {
            chord,
            reference: false,
            slot,
        }
    }
}

/// Stable action identifiers for registry-backed shortcuts.
/// Dispatch matches on these, never on key codes; their stable
/// string ids are suitable for future configurable overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionId {
    ViewQuit,
    ViewMoveUp,
    ViewMoveDown,
    ViewPageUp,
    ViewPageDown,
    ViewScrollPageUp,
    ViewScrollPageDown,
    ViewSelectFirst,
    ViewSelectLast,
    ViewCollapse,
    ViewExpand,
    ViewEnterEdit,
    ViewToggleCompact,
    ViewToggleComments,
    ViewCycleTheme,
    ViewOpenAsk,
    ViewOpenFind,
    ViewNextMatch,
    ViewPreviousMatch,
    ViewSelectAllRows,
    ViewExtendSelectionUp,
    ViewExtendSelectionDown,
    ViewDeleteSelectedRows,
    ViewToggleChromeBar,
    ViewToggleGitBar,
    EditSave,
    EditUndo,
    EditRedo,
    EditCopy,
    EditCut,
    EditSelectAll,
    EditFind,
    EditLeave,
    AskClose,
    AskToggleProvider,
    AskTestConnection,
    AskScrollUp,
    AskScrollDown,
    AskPageUp,
    AskPageDown,
}

impl ActionId {
    /// Every configurable action, for validation/tests.
    pub const ALL: &'static [ActionId] = &[
        ActionId::ViewQuit,
        ActionId::ViewMoveUp,
        ActionId::ViewMoveDown,
        ActionId::ViewPageUp,
        ActionId::ViewPageDown,
        ActionId::ViewScrollPageUp,
        ActionId::ViewScrollPageDown,
        ActionId::ViewSelectFirst,
        ActionId::ViewSelectLast,
        ActionId::ViewCollapse,
        ActionId::ViewExpand,
        ActionId::ViewEnterEdit,
        ActionId::ViewToggleCompact,
        ActionId::ViewToggleComments,
        ActionId::ViewCycleTheme,
        ActionId::ViewOpenAsk,
        ActionId::ViewOpenFind,
        ActionId::ViewNextMatch,
        ActionId::ViewPreviousMatch,
        ActionId::ViewSelectAllRows,
        ActionId::ViewExtendSelectionUp,
        ActionId::ViewExtendSelectionDown,
        ActionId::ViewDeleteSelectedRows,
        ActionId::ViewToggleChromeBar,
        ActionId::ViewToggleGitBar,
        ActionId::EditSave,
        ActionId::EditUndo,
        ActionId::EditRedo,
        ActionId::EditCopy,
        ActionId::EditCut,
        ActionId::EditSelectAll,
        ActionId::EditFind,
        ActionId::EditLeave,
        ActionId::AskClose,
        ActionId::AskToggleProvider,
        ActionId::AskTestConnection,
        ActionId::AskScrollUp,
        ActionId::AskScrollDown,
        ActionId::AskPageUp,
        ActionId::AskPageDown,
    ];

    /// Stable identifier for future binding overrides/conflict
    /// diagnostics.
    pub const fn stable_id(self) -> &'static str {
        match self {
            ActionId::ViewQuit => "view.quit",
            ActionId::ViewMoveUp => "view.move_up",
            ActionId::ViewMoveDown => "view.move_down",
            ActionId::ViewPageUp => "view.page_up",
            ActionId::ViewPageDown => "view.page_down",
            ActionId::ViewScrollPageUp => "view.scroll_page_up",
            ActionId::ViewScrollPageDown => "view.scroll_page_down",
            ActionId::ViewSelectFirst => "view.select_first",
            ActionId::ViewSelectLast => "view.select_last",
            ActionId::ViewCollapse => "view.collapse",
            ActionId::ViewExpand => "view.expand",
            ActionId::ViewEnterEdit => "view.enter_edit",
            ActionId::ViewToggleCompact => "view.toggle_compact",
            ActionId::ViewToggleComments => "view.toggle_comments",
            ActionId::ViewCycleTheme => "view.cycle_theme",
            ActionId::ViewOpenAsk => "view.open_ask",
            ActionId::ViewOpenFind => "view.open_find",
            ActionId::ViewNextMatch => "view.next_match",
            ActionId::ViewPreviousMatch => "view.previous_match",
            ActionId::ViewSelectAllRows => "view.select_all_rows",
            ActionId::ViewExtendSelectionUp => "view.extend_selection_up",
            ActionId::ViewExtendSelectionDown => "view.extend_selection_down",
            ActionId::ViewDeleteSelectedRows => "view.delete_selected_rows",
            ActionId::ViewToggleChromeBar => "view.toggle_chrome_bar",
            ActionId::ViewToggleGitBar => "view.toggle_git_bar",
            ActionId::EditSave => "editor.save",
            ActionId::EditUndo => "editor.undo",
            ActionId::EditRedo => "editor.redo",
            ActionId::EditCopy => "editor.copy",
            ActionId::EditCut => "editor.cut",
            ActionId::EditSelectAll => "editor.select_all",
            ActionId::EditFind => "editor.find",
            ActionId::EditLeave => "editor.leave",
            ActionId::AskClose => "ask.close",
            ActionId::AskToggleProvider => "ask.toggle_provider_selector",
            ActionId::AskTestConnection => "ask.test_connection",
            ActionId::AskScrollUp => "ask.scroll_up",
            ActionId::AskScrollDown => "ask.scroll_down",
            ActionId::AskPageUp => "ask.page_up",
            ActionId::AskPageDown => "ask.page_down",
        }
    }

    pub fn from_stable_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|a| a.stable_id() == id)
    }
}

/// Interaction context of a binding. Context-specific reuse of a
/// key (Esc, Up/Down, Ctrl+A, Ctrl+P, Ctrl+T, ...) is expressed by
/// different actions in different contexts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Context {
    CodeView,
    SectionEditor,
    AskPanel,
    AskPanelCommand,
    AskPanelPromptEdit,
    FindBar,
    ProviderSelector,
    ProviderForm,
    CredentialForm,
    ModelEntry,
    Settings,
    SettingsKeyboard,
}

impl Context {
    pub const fn label(self) -> &'static str {
        match self {
            Context::CodeView => "code view",
            Context::SectionEditor => "section editor",
            Context::AskPanel => "ask panel",
            Context::AskPanelCommand => "ask panel, command mode",
            Context::AskPanelPromptEdit => "ask panel, prompt edit",
            Context::FindBar => "find bar",
            Context::ProviderSelector => "provider selector",
            Context::ProviderForm => "provider form",
            Context::CredentialForm => "credential form",
            Context::ModelEntry => "manual model entry",
            Context::Settings => "settings",
            Context::SettingsKeyboard => "shortcut grid",
        }
    }
}

/// Whether two contexts can own the same key event at the same
/// time (or one can shadow the other conditionally). Modal views
/// that own all input are mutually exclusive with the view beneath,
/// so they may reuse keys freely; command mode and prompt editing
/// partially overlay the ask panel and therefore overlap it.
pub fn contexts_overlap(a: Context, b: Context) -> bool {
    if a == b {
        return true;
    }
    use Context::*;
    matches!(
        (a, b),
        (AskPanel, AskPanelCommand)
            | (AskPanelCommand, AskPanel)
            | (AskPanel, AskPanelPromptEdit)
            | (AskPanelPromptEdit, AskPanel)
    )
}

/// Parse a stored override chord value (the canonical storage form,
/// for example `q`, `G`, `ctrl+shift+z`, `alt+pageup`, `space`) into
/// an exact-match chord. Modifier prefixes are case-insensitive;
/// character keys keep their exact case.
pub fn parse_chord(text: &str) -> Result<KeyChord, String> {
    let s = text.trim();
    if s.is_empty() {
        return Err("empty key chord".to_string());
    }
    let mut rest = s;
    let mut mods = Modifiers::NONE;
    loop {
        let lower = rest.to_ascii_lowercase();
        if lower.starts_with("ctrl+") {
            mods = mods.plus(Modifiers::CONTROL);
            rest = &rest[5..];
        } else if lower.starts_with("alt+") {
            mods = mods.plus(Modifiers::ALT);
            rest = &rest[4..];
        } else if lower.starts_with("shift+") {
            mods = mods.plus(Modifiers::SHIFT);
            rest = &rest[6..];
        } else {
            break;
        }
    }
    if rest.is_empty() {
        return Err("missing key in chord".to_string());
    }
    let key = if rest == " " {
        Key::Char(' ')
    } else if rest.chars().count() == 1 {
        Key::Char(rest.chars().next().unwrap())
    } else {
        let lower = rest.to_ascii_lowercase();
        match lower.as_str() {
            "space" => Key::Char(' '),
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "pageup" | "pgup" => Key::PageUp,
            "pagedown" | "pgdn" => Key::PageDown,
            "home" => Key::Home,
            "end" => Key::End,
            "enter" => Key::Enter,
            "esc" | "escape" => Key::Esc,
            "tab" => Key::Tab,
            "backtab" => Key::BackTab,
            "backspace" => Key::Backspace,
            "delete" | "del" => Key::Delete,
            _ => return Err(format!("unsupported key {rest:?}")),
        }
    };
    Ok(KeyChord::exact(key, mods))
}

/// Overlap of two chords under their actual modifier-matching
/// semantics: true when some concrete modifier combination would
/// match both. Comparing serialized chord text is not enough
/// (`q` with Any overlaps `Alt+Q`/`Alt+q`; `c` with Without(CTRL)
/// does not overlap `Ctrl+C` with Contains(CTRL)).
pub fn chords_overlap(a: &KeyChord, b: &KeyChord) -> bool {
    if a.key != b.key {
        return false;
    }
    (0u8..16).any(|bits| a.matches_modifier_bits(bits) && b.matches_modifier_bits(bits))
}

/// One effective configurable binding slot: a stable action id plus
/// the slot id of one default binding slot (which may carry folded
/// match aliases). An override replaces the whole slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotBinding {
    pub action: ActionId,
    pub slot: String,
    pub context: Context,
    pub label: &'static str,
    /// Effective primary chord; `None` for an initially unassigned slot.
    pub primary: Option<KeyChord>,
    pub default_primary: Option<KeyChord>,
    pub chords: Vec<KeyChord>,
    pub default_chords: Vec<KeyChord>,
    pub overridden: bool,
}

impl SlotBinding {
    pub fn primary_display(&self) -> String {
        self.primary
            .map(|c| c.display())
            .unwrap_or_else(|| "unassigned".to_string())
    }

    pub fn default_display(&self) -> String {
        self.default_primary
            .map(|c| c.display())
            .unwrap_or_else(|| "unassigned".to_string())
    }
}

/// The effective keymap: built-in defaults with validated user
/// overrides applied. This is the single object both dispatch and
/// the shortcut grid consume; a default Keymap with no overrides is
/// exactly the C3.3A default behaviour.
#[derive(Debug, Clone)]
pub struct Keymap {
    overrides: BTreeMap<String, KeyChord>,
    slots: Vec<SlotBinding>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::from_overrides(BTreeMap::new())
    }
}

impl Keymap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build the effective keymap from a complete override map whose
    /// keys are `<action stable id>@<slot id>` and values are exact
    /// chords. Invalid keys are ignored (callers validate stored
    /// entries before building; this is defensive).
    pub fn from_overrides(overrides: BTreeMap<String, KeyChord>) -> Self {
        let mut slots: Vec<SlotBinding> = Vec::new();
        for spec in BINDINGS {
            let BindingKind::Action(action) = spec.kind else {
                continue;
            };
            struct Group {
                slot: String,
                primary: Option<KeyChord>,
                chords: Vec<KeyChord>,
                reference: bool,
            }
            let mut groups: Vec<Group> = Vec::new();
            for d in spec.defaults {
                if d.reference {
                    let slot = d.chord.storage_string();
                    groups.push(Group {
                        slot,
                        primary: Some(d.chord),
                        chords: vec![d.chord],
                        reference: true,
                    });
                } else if let Some(g) = groups.iter_mut().find(|g| g.slot == d.slot) {
                    g.chords.push(d.chord);
                    let _ = g.reference;
                }
            }
            if groups.is_empty() {
                // A configurable action with no default binding starts
                // as one unassigned slot that can be captured/assigned.
                groups.push(Group {
                    slot: "unassigned".to_string(),
                    primary: None,
                    chords: Vec::new(),
                    reference: true,
                });
            }
            for g in groups {
                let key = format!("{}@{}", action.stable_id(), g.slot);
                let override_chord = overrides.get(&key).copied();
                let (primary, chords, overridden) = match override_chord {
                    Some(c) => (Some(c), vec![c], true),
                    None => (g.primary, g.chords.clone(), false),
                };
                slots.push(SlotBinding {
                    action,
                    slot: g.slot,
                    context: spec.context,
                    label: spec.label,
                    primary,
                    default_primary: g.primary,
                    chords,
                    default_chords: g.chords,
                    overridden,
                });
            }
        }
        Self { overrides, slots }
    }

    pub fn overrides(&self) -> &BTreeMap<String, KeyChord> {
        &self.overrides
    }

    pub fn override_count(&self) -> usize {
        self.overrides.len()
    }

    pub fn slots(&self) -> &[SlotBinding] {
        &self.slots
    }

    pub fn slot(&self, action: ActionId, slot: &str) -> Option<&SlotBinding> {
        self.slots
            .iter()
            .find(|s| s.action == action && s.slot == slot)
    }

    pub fn action_slots(&self, action: ActionId) -> impl Iterator<Item = &SlotBinding> {
        self.slots.iter().filter(move |s| s.action == action)
    }

    /// Display text of the action's first effective binding slot.
    pub fn primary_display(&self, action: ActionId) -> Option<String> {
        self.action_slots(action)
            .next()
            .map(SlotBinding::primary_display)
    }

    /// Every slot as (action, slot id), used to validate stored
    /// override keys.
    pub fn override_key_valid(key: &str) -> bool {
        let Some((action_id, slot)) = key.split_once('@') else {
            return false;
        };
        let Some(action) = ActionId::from_stable_id(action_id) else {
            return false;
        };
        spec_slots(action).iter().any(|s| *s == slot)
    }

    pub fn split_override_key(key: &str) -> Option<(ActionId, String)> {
        let (action_id, slot) = key.split_once('@')?;
        let action = ActionId::from_stable_id(action_id)?;
        if spec_slots(action).iter().any(|s| *s == slot) {
            Some((action, slot.to_string()))
        } else {
            None
        }
    }

    pub fn with_override(&self, key: String, chord: KeyChord) -> Self {
        let mut overrides = self.overrides.clone();
        overrides.insert(key, chord);
        Self::from_overrides(overrides)
    }

    pub fn without_override(&self, key: &str) -> Self {
        let mut overrides = self.overrides.clone();
        overrides.remove(key);
        Self::from_overrides(overrides)
    }

    pub fn without_all_overrides(&self) -> Self {
        Self::from_overrides(BTreeMap::new())
    }

    /// Resolve an input event in a context against the effective
    /// bindings (most specific chord wins; table order breaks ties).
    pub fn resolve(&self, context: Context, input: &InputKey) -> Option<ActionId> {
        let mut best: Option<(ActionId, u16)> = None;
        for slot in &self.slots {
            if slot.context != context {
                continue;
            }
            for chord in &slot.chords {
                if !chord.matches(input) {
                    continue;
                }
                let score = chord.specificity();
                if best.is_none_or(|(_, best_score)| score > best_score) {
                    best = Some((slot.action, score));
                }
            }
        }
        best.map(|(action, _)| action)
    }

    pub fn resolve_key_event(&self, context: Context, event: KeyEvent) -> Option<ActionId> {
        self.resolve(context, &InputKey::from_key_event(event))
    }

    /// Validate assigning `chord` to (action, slot) against the
    /// effective keymap, reserved controls and higher-priority fixed
    /// handlers in overlapping contexts. Returns a human-readable
    /// rejection with the conflicting action/control and context.
    pub fn validate_assignment(
        &self,
        action: ActionId,
        slot: &str,
        chord: KeyChord,
    ) -> Result<(), String> {
        let Some(target) = self.slot(action, slot) else {
            return Err(format!("unknown binding slot {slot:?}"));
        };
        let shown = chord.display();
        // 1. Other effective configurable slots in overlapping contexts.
        for other in &self.slots {
            if other.action == action && other.slot == slot {
                continue;
            }
            if !contexts_overlap(other.context, target.context) {
                continue;
            }
            if other
                .chords
                .iter()
                .any(|existing| chords_overlap(existing, &chord))
            {
                return Err(format!(
                    "{shown} conflicts with \"{}\" in {}",
                    other.label,
                    other.context.label()
                ));
            }
        }
        // 2. Reserved controls in overlapping contexts.
        for spec in BINDINGS {
            if !spec.is_reserved() || !contexts_overlap(spec.context, target.context) {
                continue;
            }
            if let Some(reserved) = spec
                .defaults
                .iter()
                .map(|d| d.chord)
                .find(|c| chords_overlap(c, &chord))
            {
                return Err(format!(
                    "{shown} is reserved for the fixed control \"{}\" in {} ({})",
                    spec.label,
                    spec.context.label(),
                    reserved.display()
                ));
            }
        }
        // 3. Higher-priority guards implemented in the handlers
        // (open-grid key, text-entry primitives). Checked under the
        // same concrete modifier combinations the candidate matches.
        if let Some(reason) = guard_conflict(target.context, &chord) {
            return Err(format!(
                "{shown} conflicts with {reason} in {}",
                target.context.label()
            ));
        }
        Ok(())
    }
}

/// Higher-priority fixed handlers per context, expressed as
/// predicates over a concrete (key, modifier bits) event.
fn guard_conflict(context: Context, chord: &KeyChord) -> Option<&'static str> {
    for bits in 0u8..16 {
        if !chord.matches_modifier_bits(bits) {
            continue;
        }
        let mods = Modifiers(bits);
        let ctrl = mods.contains(Modifiers::CONTROL);
        let alt = mods.contains(Modifiers::ALT);
        let shift = mods.contains(Modifiers::SHIFT);
        if contexts_overlap(context, Context::CodeView) {
            // `?` opens the shortcut grid in the plain view before
            // registry dispatch.
            if matches!(chord.key, Key::Char('?')) && !ctrl && !alt {
                return Some("the shortcut-grid open control (?)");
            }
            if matches!(chord.key, Key::Char('/')) && shift && !ctrl && !alt {
                return Some("the shortcut-grid open control (?)");
            }
        }
        match context {
            Context::SectionEditor => match chord.key {
                Key::Enter
                | Key::Backspace
                | Key::Delete
                | Key::Left
                | Key::Right
                | Key::Up
                | Key::Down
                | Key::Home
                | Key::End => return Some("fixed text editing"),
                Key::Char(_) if !ctrl && !alt => return Some("fixed text editing"),
                _ => {}
            },
            Context::AskPanel => match chord.key {
                Key::Enter
                | Key::Backspace
                | Key::Delete
                | Key::Left
                | Key::Right
                | Key::Home
                | Key::End => return Some("fixed chat input editing"),
                Key::Char(_) if !ctrl && !alt => return Some("fixed chat input editing"),
                _ => {}
            },
            _ => {}
        }
    }
    None
}

fn spec_slots_from_defaults(spec: &BindingSpec) -> Vec<String> {
    let slots: Vec<String> = spec
        .defaults
        .iter()
        .filter(|d| d.reference)
        .map(|d| d.chord.storage_string())
        .collect();
    if slots.is_empty() {
        vec!["unassigned".to_string()]
    } else {
        slots
    }
}

fn spec_slots(action: ActionId) -> Vec<String> {
    let Some(spec) = BINDINGS.iter().find(|s| s.action() == Some(action)) else {
        return Vec::new();
    };
    spec_slots_from_defaults(spec)
}

static DEFAULT_KEYMAP: OnceLock<Keymap> = OnceLock::new();

pub fn default_keymap() -> &'static Keymap {
    DEFAULT_KEYMAP.get_or_init(Keymap::new)
}

/// Semantic group for a binding, used by the shortcut grid's
/// headings and validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutGroup {
    Navigation,
    View,
    Find,
    Selection,
    Editing,
    Clipboard,
    Ai,
    Settings,
    Modal,
    TextEntry,
    Confirmation,
}

impl ShortcutGroup {
    /// Display order of the shortcut grid's groups.
    pub const ALL: &'static [ShortcutGroup] = &[
        ShortcutGroup::Navigation,
        ShortcutGroup::View,
        ShortcutGroup::Find,
        ShortcutGroup::Selection,
        ShortcutGroup::Editing,
        ShortcutGroup::Clipboard,
        ShortcutGroup::Ai,
        ShortcutGroup::Settings,
        ShortcutGroup::Modal,
        ShortcutGroup::TextEntry,
        ShortcutGroup::Confirmation,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            ShortcutGroup::Navigation => "Navigation",
            ShortcutGroup::View => "View",
            ShortcutGroup::Find => "Find",
            ShortcutGroup::Selection => "Selection",
            ShortcutGroup::Editing => "Editing",
            ShortcutGroup::Clipboard => "Clipboard",
            ShortcutGroup::Ai => "AI",
            ShortcutGroup::Settings => "Settings",
            ShortcutGroup::Modal => "Modal",
            ShortcutGroup::TextEntry => "Text entry",
            ShortcutGroup::Confirmation => "Confirmation",
        }
    }
}

/// Whether a binding is a configurable action or a reserved fixed
/// control handled by its own modal/text-entry handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingKind {
    Action(ActionId),
    Reserved,
}

/// Joins entries that form one display row in the read-only
/// reference (for example Up and Down under "move the selection").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReferenceGroup {
    pub id: &'static str,
    pub label: &'static str,
}

/// One registry entry: an action or a reserved fixed control,
/// with its human label, group, context and default chords.
/// `reference_group` joins paired actions (such as Up/Down)
/// into one shortcut-grid tile.
#[derive(Debug, Clone, Copy)]
pub struct BindingSpec {
    pub kind: BindingKind,
    pub label: &'static str,
    pub group: ShortcutGroup,
    pub context: Context,
    pub defaults: &'static [DefaultChord],
    pub reference_group: Option<ReferenceGroup>,
}

impl BindingSpec {
    pub const fn action(&self) -> Option<ActionId> {
        match self.kind {
            BindingKind::Action(id) => Some(id),
            BindingKind::Reserved => None,
        }
    }

    pub const fn is_configurable(&self) -> bool {
        matches!(self.kind, BindingKind::Action(_))
    }

    pub const fn is_reserved(&self) -> bool {
        matches!(self.kind, BindingKind::Reserved)
    }

    fn shown_chords(&self) -> Vec<KeyChord> {
        self.defaults
            .iter()
            .filter(|d| d.reference)
            .map(|d| d.chord)
            .collect()
    }
}

const fn reserved_spec(
    label: &'static str,
    group: ShortcutGroup,
    context: Context,
    defaults: &'static [DefaultChord],
) -> BindingSpec {
    BindingSpec {
        kind: BindingKind::Reserved,
        label,
        group,
        context,
        defaults,
        reference_group: None,
    }
}

const CTRL: Modifiers = Modifiers::CONTROL;
const ALT: Modifiers = Modifiers::ALT;
const SHIFT: Modifiers = Modifiers::SHIFT;

/// The one registry table. Configurable entries are dispatch's
/// source of truth; reserved entries are fixed controls documented
/// for the read-only reference only.
pub static BINDINGS: &[BindingSpec] = &[
    // ---- Code view (configurable) ----
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewQuit),
        label: "Quit",
        group: ShortcutGroup::View,
        context: Context::CodeView,
        defaults: &[
            DefaultChord::shown(KeyChord::plain(Key::Char('q'))),
            DefaultChord::shown(KeyChord::plain(Key::Esc)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewMoveUp),
        label: "Up",
        group: ShortcutGroup::Navigation,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Up))],
        reference_group: Some(ReferenceGroup {
            id: "view.move",
            label: "move the selection",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewMoveDown),
        label: "Down",
        group: ShortcutGroup::Navigation,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Down))],
        reference_group: Some(ReferenceGroup {
            id: "view.move",
            label: "move the selection",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewPageUp),
        label: "Page up",
        group: ShortcutGroup::Navigation,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::PageUp))],
        reference_group: Some(ReferenceGroup {
            id: "view.page",
            label: "page up / down",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewPageDown),
        label: "Page down",
        group: ShortcutGroup::Navigation,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::PageDown))],
        reference_group: Some(ReferenceGroup {
            id: "view.page",
            label: "page up / down",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewSelectFirst),
        label: "First",
        group: ShortcutGroup::Navigation,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Char('g')))],
        reference_group: Some(ReferenceGroup {
            id: "view.first_last",
            label: "first / last section",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewSelectLast),
        label: "Last",
        group: ShortcutGroup::Navigation,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Char('G')))],
        reference_group: Some(ReferenceGroup {
            id: "view.first_last",
            label: "first / last section",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewCollapse),
        label: "Collapse",
        group: ShortcutGroup::Navigation,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Left))],
        reference_group: Some(ReferenceGroup {
            id: "view.collapse_expand",
            label: "collapse / expand the selected section",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewExpand),
        label: "Expand",
        group: ShortcutGroup::Navigation,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Right))],
        reference_group: Some(ReferenceGroup {
            id: "view.collapse_expand",
            label: "collapse / expand the selected section",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewEnterEdit),
        label: "Edit",
        group: ShortcutGroup::Editing,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Enter))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewToggleCompact),
        label: "Compact",
        group: ShortcutGroup::View,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::without(
            Key::Char('c'),
            CTRL,
        ))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewToggleComments),
        label: "Comments",
        group: ShortcutGroup::View,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Char('m')))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewCycleTheme),
        label: "Theme",
        group: ShortcutGroup::View,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Char('t')))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewOpenAsk),
        label: "Open AI",
        group: ShortcutGroup::View,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Char('a')))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewOpenFind),
        label: "Find",
        group: ShortcutGroup::Find,
        context: Context::CodeView,
        defaults: &[
            DefaultChord::shown(KeyChord::plain(Key::Char('/'))),
            DefaultChord::shown(KeyChord::contains(Key::Char('f'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewNextMatch),
        label: "Next match",
        group: ShortcutGroup::Find,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::without(
            Key::Char('n'),
            CTRL,
        ))],
        reference_group: Some(ReferenceGroup {
            id: "view.find_cycle",
            label: "next / previous find match",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewPreviousMatch),
        label: "Prev match",
        group: ShortcutGroup::Find,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::without(
            Key::Char('N'),
            CTRL,
        ))],
        reference_group: Some(ReferenceGroup {
            id: "view.find_cycle",
            label: "next / previous find match",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewSelectAllRows),
        label: "Select rows",
        group: ShortcutGroup::Selection,
        context: Context::CodeView,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('a'), CTRL)),
            DefaultChord::alias("ctrl+a", KeyChord::contains(Key::Char('A'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewExtendSelectionUp),
        label: "Extend up",
        group: ShortcutGroup::Selection,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::contains(
            Key::Up,
            SHIFT,
        ))],
        reference_group: Some(ReferenceGroup {
            id: "view.extend",
            label: "extend the selection",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewExtendSelectionDown),
        label: "Extend down",
        group: ShortcutGroup::Selection,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::contains(
            Key::Down,
            SHIFT,
        ))],
        reference_group: Some(ReferenceGroup {
            id: "view.extend",
            label: "extend the selection",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewDeleteSelectedRows),
        label: "Delete rows",
        group: ShortcutGroup::Selection,
        context: Context::CodeView,
        defaults: &[
            DefaultChord::shown(KeyChord::plain(Key::Backspace)),
            DefaultChord::shown(KeyChord::plain(Key::Delete)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewToggleChromeBar),
        label: "Chrome bar",
        group: ShortcutGroup::View,
        context: Context::CodeView,
        defaults: &[],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewToggleGitBar),
        label: "Git bar",
        group: ShortcutGroup::View,
        context: Context::CodeView,
        defaults: &[],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewScrollPageUp),
        label: "Scroll up",
        group: ShortcutGroup::Navigation,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::exact(Key::PageUp, ALT))],
        reference_group: Some(ReferenceGroup {
            id: "view.scroll_page",
            label: "scroll the viewport up / down",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewScrollPageDown),
        label: "Scroll down",
        group: ShortcutGroup::Navigation,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::exact(Key::PageDown, ALT))],
        reference_group: Some(ReferenceGroup {
            id: "view.scroll_page",
            label: "scroll the viewport up / down",
        }),
    },
    // ---- Code view reserved (fixed guards/precedence rows) ----
    reserved_spec(
        "no-op (copies a rendered-text selection when one exists)",
        ShortcutGroup::View,
        Context::CodeView,
        &[
            DefaultChord::shown(KeyChord::contains(Key::Char('c'), CTRL)),
            DefaultChord::alias("ctrl+c", KeyChord::contains(Key::Char('C'), CTRL)),
        ],
    ),
    reserved_spec(
        "open the shortcut grid",
        ShortcutGroup::View,
        Context::CodeView,
        &[DefaultChord::shown(KeyChord::without(
            Key::Char('?'),
            CTRL.plus(ALT),
        ))],
    ),
    // ---- Ask panel (configurable) ----
    reserved_spec(
        "send the message",
        ShortcutGroup::TextEntry,
        Context::AskPanel,
        &[DefaultChord::shown(KeyChord::plain(Key::Enter))],
    ),
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskClose),
        label: "Close",
        group: ShortcutGroup::Ai,
        context: Context::AskPanel,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskToggleProvider),
        label: "Provider",
        group: ShortcutGroup::Ai,
        context: Context::AskPanel,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('p'), CTRL)),
            DefaultChord::alias("ctrl+p", KeyChord::contains(Key::Char('P'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskTestConnection),
        label: "Test connection",
        group: ShortcutGroup::Ai,
        context: Context::AskPanel,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('t'), CTRL)),
            DefaultChord::alias("ctrl+t", KeyChord::contains(Key::Char('T'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskScrollUp),
        label: "Scroll up",
        group: ShortcutGroup::Ai,
        context: Context::AskPanel,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Up))],
        reference_group: Some(ReferenceGroup {
            id: "ask.scroll",
            label: "scroll the transcript",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskScrollDown),
        label: "Scroll down",
        group: ShortcutGroup::Ai,
        context: Context::AskPanel,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Down))],
        reference_group: Some(ReferenceGroup {
            id: "ask.scroll",
            label: "scroll the transcript",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskPageUp),
        label: "Page up",
        group: ShortcutGroup::Ai,
        context: Context::AskPanel,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::PageUp))],
        reference_group: Some(ReferenceGroup {
            id: "ask.page",
            label: "scroll the transcript by page",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskPageDown),
        label: "Page down",
        group: ShortcutGroup::Ai,
        context: Context::AskPanel,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::PageDown))],
        reference_group: Some(ReferenceGroup {
            id: "ask.page",
            label: "scroll the transcript by page",
        }),
    },
    // ---- Ask panel reserved (text entry / command mode / prompt edit) ----
    reserved_spec(
        "start a local command (try /settings)",
        ShortcutGroup::TextEntry,
        Context::AskPanel,
        &[DefaultChord::shown(KeyChord::plain(Key::Char('/')))],
    ),
    reserved_spec(
        "navigate command suggestions",
        ShortcutGroup::Modal,
        Context::AskPanelCommand,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Up)),
            DefaultChord::shown(KeyChord::plain(Key::Down)),
        ],
    ),
    reserved_spec(
        "complete the highlighted command",
        ShortcutGroup::Modal,
        Context::AskPanelCommand,
        &[DefaultChord::shown(KeyChord::plain(Key::Tab))],
    ),
    reserved_spec(
        "dismiss the command suggestions",
        ShortcutGroup::Modal,
        Context::AskPanelCommand,
        &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
    ),
    reserved_spec(
        "save the prompt extra",
        ShortcutGroup::Confirmation,
        Context::AskPanelPromptEdit,
        &[DefaultChord::shown(KeyChord::plain(Key::Enter))],
    ),
    reserved_spec(
        "cancel the prompt edit",
        ShortcutGroup::Confirmation,
        Context::AskPanelPromptEdit,
        &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
    ),
    // ---- Find bar reserved (fixed text-input modal) ----
    reserved_spec(
        "close the find bar",
        ShortcutGroup::Modal,
        Context::FindBar,
        &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
    ),
    reserved_spec(
        "cycle to the next match",
        ShortcutGroup::Modal,
        Context::FindBar,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Enter)),
            DefaultChord::shown(KeyChord::plain(Key::Down)),
        ],
    ),
    reserved_spec(
        "cycle to the previous match",
        ShortcutGroup::Modal,
        Context::FindBar,
        &[
            DefaultChord::shown(KeyChord::contains(Key::Enter, SHIFT)),
            DefaultChord::shown(KeyChord::plain(Key::Up)),
        ],
    ),
    reserved_spec(
        "edit the search query",
        ShortcutGroup::TextEntry,
        Context::FindBar,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Backspace)),
            DefaultChord::shown(KeyChord::plain(Key::Delete)),
            DefaultChord::shown(KeyChord::plain(Key::Left)),
            DefaultChord::shown(KeyChord::plain(Key::Right)),
            DefaultChord::shown(KeyChord::plain(Key::Home)),
            DefaultChord::shown(KeyChord::plain(Key::End)),
        ],
    ),
    // ---- Provider/modal selector reserved ----
    reserved_spec(
        "close the selector (presets: step back)",
        ShortcutGroup::Modal,
        Context::ProviderSelector,
        &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
    ),
    reserved_spec(
        "close the selector",
        ShortcutGroup::Modal,
        Context::ProviderSelector,
        &[DefaultChord::shown(KeyChord::contains(Key::Char('p'), CTRL))],
    ),
    reserved_spec(
        "switch to the next selector list",
        ShortcutGroup::Modal,
        Context::ProviderSelector,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Tab)),
            DefaultChord::shown(KeyChord::plain(Key::Right)),
        ],
    ),
    reserved_spec(
        "switch to the previous selector list",
        ShortcutGroup::Modal,
        Context::ProviderSelector,
        &[
            DefaultChord::shown(KeyChord::plain(Key::BackTab)),
            DefaultChord::shown(KeyChord::plain(Key::Left)),
        ],
    ),
    reserved_spec(
        "move the selector selection",
        ShortcutGroup::Modal,
        Context::ProviderSelector,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Up)),
            DefaultChord::shown(KeyChord::plain(Key::Down)),
        ],
    ),
    reserved_spec(
        "open the selected selector row",
        ShortcutGroup::Modal,
        Context::ProviderSelector,
        &[DefaultChord::shown(KeyChord::plain(Key::Enter))],
    ),
    reserved_spec(
        "delete the last model-filter character",
        ShortcutGroup::TextEntry,
        Context::ProviderSelector,
        &[DefaultChord::shown(KeyChord::plain(Key::Backspace))],
    ),
    reserved_spec(
        "remove the selected provider (press twice to confirm)",
        ShortcutGroup::Confirmation,
        Context::ProviderSelector,
        &[DefaultChord::shown(KeyChord::plain(Key::Delete))],
    ),
    reserved_spec(
        "test the selected provider's connection (press twice to confirm)",
        ShortcutGroup::Confirmation,
        Context::ProviderSelector,
        &[
            DefaultChord::shown(KeyChord::contains(Key::Char('t'), CTRL)),
            DefaultChord::alias("ctrl+t", KeyChord::contains(Key::Char('T'), CTRL)),
        ],
    ),
    // ---- Provider form reserved ----
    reserved_spec(
        "close the provider form",
        ShortcutGroup::Modal,
        Context::ProviderForm,
        &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
    ),
    reserved_spec(
        "move to the next form field",
        ShortcutGroup::Modal,
        Context::ProviderForm,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Tab)),
            DefaultChord::shown(KeyChord::plain(Key::Down)),
        ],
    ),
    reserved_spec(
        "move to the previous form field",
        ShortcutGroup::Modal,
        Context::ProviderForm,
        &[
            DefaultChord::shown(KeyChord::plain(Key::BackTab)),
            DefaultChord::shown(KeyChord::plain(Key::Up)),
        ],
    ),
    reserved_spec(
        "confirm the form or advance to the next field",
        ShortcutGroup::Modal,
        Context::ProviderForm,
        &[DefaultChord::shown(KeyChord::plain(Key::Enter))],
    ),
    reserved_spec(
        "move the cursor or cycle the auth method",
        ShortcutGroup::TextEntry,
        Context::ProviderForm,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Left)),
            DefaultChord::shown(KeyChord::plain(Key::Right)),
        ],
    ),
    reserved_spec(
        "edit the field text",
        ShortcutGroup::TextEntry,
        Context::ProviderForm,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Backspace)),
            DefaultChord::shown(KeyChord::plain(Key::Delete)),
        ],
    ),
    reserved_spec(
        "approve plaintext storage when prompted",
        ShortcutGroup::Confirmation,
        Context::ProviderForm,
        &[DefaultChord::shown(KeyChord::plain(Key::Char('y')))],
    ),
    // ---- Credential form reserved ----
    reserved_spec(
        "close the credential form",
        ShortcutGroup::Modal,
        Context::CredentialForm,
        &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
    ),
    reserved_spec(
        "store the key",
        ShortcutGroup::Confirmation,
        Context::CredentialForm,
        &[DefaultChord::shown(KeyChord::plain(Key::Enter))],
    ),
    reserved_spec(
        "delete the stored key",
        ShortcutGroup::Confirmation,
        Context::CredentialForm,
        &[
            DefaultChord::shown(KeyChord::contains(Key::Char('d'), CTRL)),
            DefaultChord::alias("ctrl+d", KeyChord::contains(Key::Char('D'), CTRL)),
        ],
    ),
    reserved_spec(
        "edit the key text",
        ShortcutGroup::TextEntry,
        Context::CredentialForm,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Backspace)),
            DefaultChord::shown(KeyChord::plain(Key::Delete)),
            DefaultChord::shown(KeyChord::plain(Key::Left)),
            DefaultChord::shown(KeyChord::plain(Key::Right)),
            DefaultChord::shown(KeyChord::plain(Key::Home)),
            DefaultChord::shown(KeyChord::plain(Key::End)),
        ],
    ),
    reserved_spec(
        "approve plaintext storage when prompted",
        ShortcutGroup::Confirmation,
        Context::CredentialForm,
        &[DefaultChord::shown(KeyChord::plain(Key::Char('y')))],
    ),
    // ---- Manual model entry reserved ----
    reserved_spec(
        "close the manual model entry",
        ShortcutGroup::Modal,
        Context::ModelEntry,
        &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
    ),
    reserved_spec(
        "confirm the model id",
        ShortcutGroup::Modal,
        Context::ModelEntry,
        &[DefaultChord::shown(KeyChord::plain(Key::Enter))],
    ),
    reserved_spec(
        "edit the model id",
        ShortcutGroup::TextEntry,
        Context::ModelEntry,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Backspace)),
            DefaultChord::shown(KeyChord::plain(Key::Delete)),
            DefaultChord::shown(KeyChord::plain(Key::Left)),
            DefaultChord::shown(KeyChord::plain(Key::Right)),
            DefaultChord::shown(KeyChord::plain(Key::Home)),
            DefaultChord::shown(KeyChord::plain(Key::End)),
        ],
    ),
    // ---- Section editor (configurable) ----
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditSave),
        label: "Save",
        group: ShortcutGroup::Editing,
        context: Context::SectionEditor,
        defaults: &[DefaultChord::shown(KeyChord::contains(
            Key::Char('s'),
            CTRL,
        ))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditUndo),
        label: "Undo",
        group: ShortcutGroup::Editing,
        context: Context::SectionEditor,
        defaults: &[DefaultChord::shown(KeyChord::contains(
            Key::Char('z'),
            CTRL,
        ))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditRedo),
        label: "Redo",
        group: ShortcutGroup::Editing,
        context: Context::SectionEditor,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(
                Key::Char('z'),
                CTRL.plus(SHIFT),
            )),
            DefaultChord::shown(KeyChord::contains(Key::Char('y'), CTRL)),
            DefaultChord::alias("ctrl+shift+z", KeyChord::contains(Key::Char('Z'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditCopy),
        label: "Copy",
        group: ShortcutGroup::Clipboard,
        context: Context::SectionEditor,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('c'), CTRL)),
            DefaultChord::alias("ctrl+c", KeyChord::contains(Key::Char('C'), CTRL)),
        ],
        reference_group: Some(ReferenceGroup {
            id: "editor.copy_cut",
            label: "copy / cut the selection",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditCut),
        label: "Cut",
        group: ShortcutGroup::Clipboard,
        context: Context::SectionEditor,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('x'), CTRL)),
            DefaultChord::alias("ctrl+x", KeyChord::contains(Key::Char('X'), CTRL)),
        ],
        reference_group: Some(ReferenceGroup {
            id: "editor.copy_cut",
            label: "copy / cut the selection",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditSelectAll),
        label: "Select all",
        group: ShortcutGroup::Selection,
        context: Context::SectionEditor,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('a'), CTRL)),
            DefaultChord::alias("ctrl+a", KeyChord::contains(Key::Char('A'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditFind),
        label: "Section find",
        group: ShortcutGroup::Find,
        context: Context::SectionEditor,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('f'), CTRL)),
            DefaultChord::alias("ctrl+f", KeyChord::contains(Key::Char('F'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditLeave),
        label: "Leave",
        group: ShortcutGroup::Editing,
        context: Context::SectionEditor,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
        reference_group: None,
    },
    // ---- Section editor reserved (fixed text-entry primitives) ----
    reserved_spec(
        "delete the previous word",
        ShortcutGroup::TextEntry,
        Context::SectionEditor,
        &[DefaultChord::shown(KeyChord::contains(
            Key::Backspace,
            CTRL,
        ))],
    ),
    // ---- Settings reserved (C3.2 fixed modal view) ----
    reserved_spec(
        "select a setting",
        ShortcutGroup::Settings,
        Context::Settings,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Up)),
            DefaultChord::shown(KeyChord::plain(Key::Down)),
        ],
    ),
    reserved_spec(
        "change the selected setting",
        ShortcutGroup::Settings,
        Context::Settings,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Left)),
            DefaultChord::shown(KeyChord::plain(Key::Right)),
        ],
    ),
    reserved_spec(
        "open the setting's selector or editor",
        ShortcutGroup::Settings,
        Context::Settings,
        &[DefaultChord::shown(KeyChord::plain(Key::Enter))],
    ),
    reserved_spec(
        "return to chat",
        ShortcutGroup::Settings,
        Context::Settings,
        &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
    ),
    // ---- Shortcut grid reserved (manager controls) ----
    reserved_spec(
        "close the shortcut grid",
        ShortcutGroup::Settings,
        Context::SettingsKeyboard,
        &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
    ),
    reserved_spec(
        "navigate the shortcut grid",
        ShortcutGroup::Settings,
        Context::SettingsKeyboard,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Left)),
            DefaultChord::shown(KeyChord::plain(Key::Right)),
            DefaultChord::shown(KeyChord::plain(Key::Up)),
            DefaultChord::shown(KeyChord::plain(Key::Down)),
        ],
    ),
    reserved_spec(
        "rebind the selected shortcut",
        ShortcutGroup::Settings,
        Context::SettingsKeyboard,
        &[DefaultChord::shown(KeyChord::plain(Key::Enter))],
    ),
    reserved_spec(
        "switch the selected binding alias",
        ShortcutGroup::Settings,
        Context::SettingsKeyboard,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Tab)),
            DefaultChord::shown(KeyChord::plain(Key::BackTab)),
        ],
    ),
    reserved_spec(
        "restore the selected binding to its default",
        ShortcutGroup::Settings,
        Context::SettingsKeyboard,
        &[DefaultChord::shown(KeyChord::plain(Key::Char('r')))],
    ),
    reserved_spec(
        "restore all default bindings",
        ShortcutGroup::Settings,
        Context::SettingsKeyboard,
        &[DefaultChord::shown(KeyChord::plain(Key::Char('R')))],
    ),
];

/// Resolve an input event in a context against the default keymap
/// (no overrides). Runtime dispatch uses `Model::keybindings` so
/// user overrides take effect; this free function keeps the
/// default-registry contract handy for tests.
pub fn resolve(context: Context, input: &InputKey) -> Option<ActionId> {
    default_keymap().resolve(context, input)
}

/// Resolve a crossterm key event against the default keymap.
pub fn resolve_key_event(context: Context, event: KeyEvent) -> Option<ActionId> {
    default_keymap().resolve_key_event(context, event)
}

/// One configurable slot inside a shortcut-grid tile, carrying the
/// identity needed for capture/restore plus its effective display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileBinding {
    pub action: ActionId,
    pub slot: String,
    pub display: String,
    pub default_display: String,
    pub overridden: bool,
    pub action_label: &'static str,
    pub context_label: &'static str,
}

/// One tile of the shortcut grid, generated from the registry
/// metadata and the effective keymap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutTile {
    pub label: &'static str,
    pub keys: String,
    pub context: &'static str,
    pub configurable: bool,
    pub bindings: Vec<TileBinding>,
}

/// One group of shortcut-grid tiles, in display order.
#[derive(Debug, Clone)]
pub struct ShortcutGridGroup {
    pub group: ShortcutGroup,
    pub tiles: Vec<ShortcutTile>,
}

fn join_displays(parts: &[String]) -> String {
    if parts.len() > 1 && parts.iter().any(|p| p == "/") {
        parts.join(" or ")
    } else {
        parts.join(" / ")
    }
}

impl Keymap {
    /// Build the shortcut grid's groups and tiles from `BINDINGS`
    /// in table order, grouping by the registry's semantic
    /// `ShortcutGroup`. Only configurable application shortcuts are
    /// presented: reserved/fixed controls stay in the registry for
    /// conflict detection, dispatch precedence and validation, but
    /// are not shown as tiles. Keys and tile bindings come from the
    /// effective keymap, so the grid always agrees with dispatch.
    pub fn grid_groups(&self) -> Vec<ShortcutGridGroup> {
        struct Accum {
            group: ShortcutGroup,
            tile: ShortcutTile,
        }
        let mut accum: Vec<Accum> = Vec::new();
        for spec in BINDINGS {
            let BindingKind::Action(action) = spec.kind else {
                continue;
            };
            let slots: Vec<&SlotBinding> = self.action_slots(action).collect();
            let displays: Vec<String> = slots.iter().map(|s| s.primary_display()).collect();
            let keys = join_displays(&displays);
            let bindings: Vec<TileBinding> = slots
                .iter()
                .map(|s| TileBinding {
                    action: s.action,
                    slot: s.slot.clone(),
                    display: s.primary_display(),
                    default_display: s.default_display(),
                    overridden: s.overridden,
                    action_label: s.label,
                    context_label: s.context.label(),
                })
                .collect();
            accum.push(Accum {
                group: spec.group,
                tile: ShortcutTile {
                    label: spec.label,
                    keys,
                    context: spec.context.label(),
                    configurable: true,
                    bindings,
                },
            });
        }
        let mut out: Vec<ShortcutGridGroup> = Vec::new();
        for group in ShortcutGroup::ALL {
            let tiles: Vec<ShortcutTile> = accum
                .iter()
                .filter(|a| a.group == *group)
                .map(|a| a.tile.clone())
                .collect();
            if !tiles.is_empty() {
                out.push(ShortcutGridGroup {
                    group: *group,
                    tiles,
                });
            }
        }
        out
    }
}

/// Grid groups for the default keymap (no overrides).
pub fn grid_groups() -> Vec<ShortcutGridGroup> {
    default_keymap().grid_groups()
}

/// Validate the registry's identity/default invariants. Empty result
/// means the table is sound; the module's tests assert this stays
/// empty.
pub fn validation_problems() -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen_actions: Vec<ActionId> = Vec::new();
    let mut seen_ids: Vec<&'static str> = Vec::new();
    let mut group_meta: Vec<(&'static str, Context, bool, &'static str)> = Vec::new();
    let mut seen_chords: Vec<(Context, Key, Modifiers, ModifierMatch)> = Vec::new();

    for action in ActionId::ALL {
        let id = action.stable_id();
        if id.is_empty() {
            problems.push(format!("{action:?}: empty stable id"));
        }
        if seen_ids.contains(&id) {
            problems.push(format!("{action:?}: duplicate stable id {id}"));
        }
        seen_ids.push(id);
    }

    for (idx, spec) in BINDINGS.iter().enumerate() {
        if spec.label.trim().is_empty() {
            problems.push(format!("binding {idx}: empty label"));
        }
        if spec.context.label().trim().is_empty() {
            problems.push(format!("binding {idx}: empty context label"));
        }
        if spec.group.label().trim().is_empty() {
            problems.push(format!("binding {idx}: empty group label"));
        }
        if spec.is_reserved() {
            if spec.defaults.is_empty() {
                problems.push(format!("binding {idx}: no default chords"));
            }
            if spec.shown_chords().is_empty() {
                problems.push(format!("binding {idx}: no reference chord"));
            }
        }
        // Configurable slot ids (derived from shown chords) must be
        // unique per action, and every alias must name an existing slot.
        let slot_ids: Vec<String> = spec_slots_from_defaults(spec);
        let shown_slots: Vec<String> = spec
            .defaults
            .iter()
            .filter(|d| d.reference)
            .map(|d| d.chord.storage_string())
            .collect();
        let mut seen_slots: Vec<String> = Vec::new();
        for id in &slot_ids {
            if seen_slots.contains(id) {
                problems.push(format!("binding {idx}: duplicate slot id {id}"));
            }
            seen_slots.push(id.clone());
        }
        for d in spec.defaults {
            if !d.reference && !shown_slots.iter().any(|s| s == d.slot) {
                problems.push(format!("binding {idx}: alias names unknown slot {:?}", d.slot));
            }
        }
        match spec.kind {
            BindingKind::Action(action) => {
                if seen_actions.contains(&action) {
                    problems.push(format!("duplicate action spec: {action:?}"));
                }
                seen_actions.push(action);
            }
            BindingKind::Reserved => {
                if spec.reference_group.is_some() {
                    problems.push(format!(
                        "binding {idx}: reserved control in a reference group"
                    ));
                }
            }
        }
        if let Some(group) = spec.reference_group {
            if group.id.is_empty() || group.label.trim().is_empty() {
                problems.push(format!("binding {idx}: invalid reference group"));
            }
            if let Some(&(_, ctx, configurable, label)) =
                group_meta.iter().find(|(id, _, _, _)| *id == group.id)
            {
                if ctx != spec.context || configurable != spec.is_configurable() || label != group.label {
                    problems.push(format!(
                        "binding {idx}: inconsistent reference group {}",
                        group.id
                    ));
                }
            } else {
                group_meta.push((
                    group.id,
                    spec.context,
                    spec.is_configurable(),
                    group.label,
                ));
            }
        }
        for binding in spec.defaults {
            let chord_key = (
                spec.context,
                binding.chord.key,
                binding.chord.modifiers,
                binding.chord.matching,
            );
            if seen_chords.contains(&chord_key) {
                problems.push(format!(
                    "binding {idx}: duplicate default chord {} in {}",
                    binding.chord.display(),
                    spec.context.label()
                ));
            }
            seen_chords.push(chord_key);
        }
    }

    for action in ActionId::ALL {
        if !seen_actions.contains(action) {
            problems.push(format!("action {action:?}: missing binding spec"));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(chord: KeyChord) -> InputKey {
        let modifiers = match chord.matching {
            ModifierMatch::Contains(_) | ModifierMatch::Exact(_) => chord.modifiers,
            ModifierMatch::Without(_) | ModifierMatch::Any => Modifiers::NONE,
        };
        InputKey::new(chord.key, modifiers)
    }

    #[test]
    fn registry_is_valid_and_unique() {
        let problems = validation_problems();
        assert!(problems.is_empty(), "registry problems: {problems:?}");
        assert_eq!(ActionId::ALL.len(), 40);
        assert!(
            BINDINGS.iter().any(BindingSpec::is_reserved),
            "reserved controls are documented"
        );
        assert!(
            BINDINGS.iter().any(BindingSpec::is_configurable),
            "configurable actions exist"
        );
    }

    #[test]
    fn every_default_resolves_to_its_action() {
        for spec in BINDINGS {
            let Some(action) = spec.action() else {
                continue;
            };
            for binding in spec.defaults {
                let resolved = resolve(spec.context, &input(binding.chord));
                assert_eq!(
                    resolved,
                    Some(action),
                    "{} ({}) in {} did not resolve",
                    binding.chord.display(),
                    spec.label,
                    spec.context.label()
                );
                if !binding.reference {
                    assert!(!binding.chord.display().is_empty());
                }
            }
        }
    }

    #[test]
    fn reserved_controls_never_resolve_through_configurable_lookup() {
        for context in [
            Context::CodeView,
            Context::AskPanel,
            Context::AskPanelCommand,
            Context::FindBar,
            Context::ProviderSelector,
            Context::ProviderForm,
            Context::CredentialForm,
            Context::ModelEntry,
            Context::Settings,
            Context::SettingsKeyboard,
        ] {
            for spec in BINDINGS
                .iter()
                .filter(|s| s.context == context && s.is_reserved())
            {
                for binding in spec.defaults {
                    assert_eq!(
                        resolve(context, &input(binding.chord)),
                        None,
                        "reserved {} resolved as configurable",
                        binding.chord.display()
                    );
                }
            }
        }
    }

    #[test]
    fn case_and_modifier_distinctions_are_preserved() {
        let r = |key: Key, mods: Modifiers| resolve(Context::CodeView, &InputKey::new(key, mods));
        assert_eq!(r(Key::Char('g'), Modifiers::NONE), Some(ActionId::ViewSelectFirst));
        assert_eq!(r(Key::Char('G'), Modifiers::NONE), Some(ActionId::ViewSelectLast));
        assert_eq!(r(Key::Char('n'), Modifiers::NONE), Some(ActionId::ViewNextMatch));
        assert_eq!(r(Key::Char('N'), Modifiers::NONE), Some(ActionId::ViewPreviousMatch));
        assert_eq!(r(Key::Char('c'), Modifiers::NONE), Some(ActionId::ViewToggleCompact));
        assert_eq!(r(Key::Char('c'), CTRL), None, "view Ctrl+C stays a no-op");
        assert_eq!(r(Key::Char('C'), CTRL), None, "view Ctrl+C stays a no-op");
        assert_eq!(r(Key::Char('c'), ALT), Some(ActionId::ViewToggleCompact));
        assert_eq!(r(Key::Char('a'), CTRL), Some(ActionId::ViewSelectAllRows));
        assert_eq!(r(Key::Char('a'), Modifiers::NONE), Some(ActionId::ViewOpenAsk));
        assert_eq!(r(Key::Up, SHIFT), Some(ActionId::ViewExtendSelectionUp));
        assert_eq!(r(Key::Down, SHIFT), Some(ActionId::ViewExtendSelectionDown));
        assert_eq!(r(Key::Up, Modifiers::NONE), Some(ActionId::ViewMoveUp));
        assert_eq!(r(Key::Down, Modifiers::NONE), Some(ActionId::ViewMoveDown));
        assert_eq!(r(Key::PageUp, ALT), Some(ActionId::ViewScrollPageUp));
        assert_eq!(r(Key::PageDown, ALT), Some(ActionId::ViewScrollPageDown));
        assert_eq!(r(Key::PageUp, Modifiers::NONE), Some(ActionId::ViewPageUp));
        assert_eq!(
            r(Key::Char('f'), CTRL),
            Some(ActionId::ViewOpenFind)
        );
        assert_eq!(r(Key::Char('F'), CTRL), None, "view Ctrl+F only lowercase");
        assert_eq!(r(Key::Char('n'), CTRL), None);
    }

    #[test]
    fn edit_redo_shapes_and_context_key_reuse_are_preserved() {
        let e = |key: Key, mods: Modifiers| {
            resolve(Context::SectionEditor, &InputKey::new(key, mods))
        };
        assert_eq!(e(Key::Char('z'), CTRL), Some(ActionId::EditUndo));
        assert_eq!(
            e(Key::Char('z'), CTRL.plus(SHIFT)),
            Some(ActionId::EditRedo)
        );
        assert_eq!(
            e(Key::Char('Z'), CTRL.plus(SHIFT)),
            Some(ActionId::EditRedo)
        );
        assert_eq!(e(Key::Char('Z'), CTRL), Some(ActionId::EditRedo));
        assert_eq!(e(Key::Char('y'), CTRL), Some(ActionId::EditRedo));
        assert_eq!(e(Key::Char('c'), CTRL), Some(ActionId::EditCopy));
        assert_eq!(e(Key::Char('C'), CTRL), Some(ActionId::EditCopy));
        assert_eq!(e(Key::Char('s'), CTRL), Some(ActionId::EditSave));
        assert_eq!(e(Key::Char('S'), CTRL), None, "edit Ctrl+S only lowercase");
        assert_eq!(e(Key::Esc, Modifiers::NONE), Some(ActionId::EditLeave));
        assert_eq!(e(Key::Char('c'), Modifiers::NONE), None, "typing c in edit");

        let a = |key: Key, mods: Modifiers| {
            resolve(Context::AskPanel, &InputKey::new(key, mods))
        };
        assert_eq!(a(Key::Esc, Modifiers::NONE), Some(ActionId::AskClose));
        assert_eq!(a(Key::Char('p'), CTRL), Some(ActionId::AskToggleProvider));
        assert_eq!(a(Key::Char('P'), CTRL), Some(ActionId::AskToggleProvider));
        assert_eq!(a(Key::Char('t'), CTRL), Some(ActionId::AskTestConnection));
        assert_eq!(a(Key::Char('T'), CTRL), Some(ActionId::AskTestConnection));
        assert_eq!(a(Key::Up, Modifiers::NONE), Some(ActionId::AskScrollUp));
        assert_eq!(a(Key::PageDown, Modifiers::NONE), Some(ActionId::AskPageDown));
        assert_eq!(a(Key::Char('c'), Modifiers::NONE), None);
        assert_eq!(resolve(Context::Settings, &InputKey::new(Key::Up, Modifiers::NONE)), None);
    }

    #[test]
    fn grid_groups_derive_tiles_from_registry_metadata() {
        let groups = grid_groups();
        assert!(!groups.is_empty());
        let all: Vec<(&ShortcutGroup, &ShortcutTile)> = groups
            .iter()
            .flat_map(|g| g.tiles.iter().map(move |t| (&g.group, t)))
            .collect();
        assert!(all.iter().any(|(g, _)| **g == ShortcutGroup::Navigation));
        assert!(all.iter().any(|(g, _)| **g == ShortcutGroup::View));
        // Reserved-only groups (Modal, Text entry, Confirmation) are
        // hidden from the grid entirely, and every shown tile is a
        // configurable application shortcut.
        assert!(!all.iter().any(|(g, _)| **g == ShortcutGroup::Modal));
        assert!(!all.iter().any(|(g, _)| **g == ShortcutGroup::TextEntry));
        assert!(!all.iter().any(|(g, _)| **g == ShortcutGroup::Confirmation));
        assert!(all.iter().all(|(_, t)| t.configurable));
        assert!(
            !all.iter().any(|(_, t)| matches!(t.label, "send the message" | "close the grid"))
        );
        let contexts: Vec<&str> = all.iter().map(|(_, t)| t.context).collect();
        for ctx in ["code view", "ask panel", "section editor"] {
            assert!(contexts.contains(&ctx), "missing context {ctx}");
        }
        for ctx in [
            "find bar",
            "provider selector",
            "provider form",
            "credential form",
            "manual model entry",
            "shortcut grid",
        ] {
            assert!(!contexts.contains(&ctx), "reserved-only context {ctx} hidden");
        }
        let view = groups
            .iter()
            .find(|g| g.group == ShortcutGroup::View)
            .expect("view group");
        let quit = view
            .tiles
            .iter()
            .find(|t| t.label == "Quit")
            .expect("quit tile");
        assert_eq!(quit.keys, "q / Esc");
        assert!(quit.configurable);
        assert_eq!(quit.context, "code view");
        let theme = view
            .tiles
            .iter()
            .find(|t| t.label == "Theme")
            .expect("theme tile");
        assert_eq!(theme.keys, "t");
        let editing = groups
            .iter()
            .find(|g| g.group == ShortcutGroup::Editing)
            .expect("editing group");
        let redo = editing
            .tiles
            .iter()
            .find(|t| t.label == "Redo")
            .expect("redo tile");
        assert_eq!(redo.keys, "Ctrl+Shift+Z / Ctrl+Y");
        let undo = editing
            .tiles
            .iter()
            .find(|t| t.label == "Undo")
            .expect("undo tile");
        assert_eq!(undo.keys, "Ctrl+Z");
        let find = groups
            .iter()
            .find(|g| g.group == ShortcutGroup::Find)
            .expect("find group");
        let open_find = find
            .tiles
            .iter()
            .find(|t| t.label == "Find" && t.context == "code view")
            .expect("find tile");
        assert_eq!(open_find.keys, "/ or Ctrl+F");
        // Concise registry-derived labels (one to three short words).
        for (_, tile) in &all {
            assert!(
                tile.label.len() <= 16 && tile.label.split_whitespace().count() <= 3,
                "concise label: {:?}",
                tile.label
            );
        }
        // Group order follows ShortcutGroup::ALL.
        let order: Vec<ShortcutGroup> = groups.iter().map(|g| g.group).collect();
        let mut expected = ShortcutGroup::ALL.to_vec();
        expected.retain(|g| order.contains(g));
        assert_eq!(order, expected);
    }

    #[test]
    fn reserved_controls_are_hidden_from_grid_but_still_enforced() {
        let map = Keymap::new();
        let groups = map.grid_groups();
        // Every grid tile is configurable; no reserved control is shown.
        let tiles: Vec<&ShortcutTile> =
            groups.iter().flat_map(|g| g.tiles.iter()).collect();
        assert!(!tiles.is_empty());
        assert!(tiles.iter().all(|t| t.configurable && !t.bindings.is_empty()));
        let reserved_labels: Vec<&str> = BINDINGS
            .iter()
            .filter(|s| s.is_reserved())
            .map(|s| s.label)
            .collect();
        for tile in &tiles {
            assert!(
                !reserved_labels.contains(&tile.label),
                "reserved control shown in grid: {}",
                tile.label
            );
        }
        // Reserved controls stay enforced during conflict validation.
        let err = map
            .validate_assignment(
                ActionId::ViewCycleTheme,
                "t",
                KeyChord::exact(Key::Char('c'), CTRL),
            )
            .unwrap_err();
        assert!(err.contains("reserved"), "{err}");
        assert!(err.contains("rendered-text selection"), "{err}");
        let err = map
            .validate_assignment(
                ActionId::ViewCycleTheme,
                "t",
                KeyChord::exact(Key::Char('?'), SHIFT),
            )
            .unwrap_err();
        assert!(
            err.contains("shortcut-grid open control") || err.contains("open the shortcut grid"),
            "{err}"
        );
    }

    fn keymap_with(entries: &[(&str, &str)]) -> Keymap {
        let mut overrides = BTreeMap::new();
        for (key, chord) in entries {
            overrides.insert(
                key.to_string(),
                parse_chord(chord).unwrap_or_else(|e| panic!("{chord}: {e}")),
            );
        }
        Keymap::from_overrides(overrides)
    }

    #[test]
    fn stored_chord_parser_preserves_case_and_modifiers() {
        assert_eq!(
            parse_chord("ctrl+shift+z").unwrap().storage_string(),
            "ctrl+shift+z"
        );
        assert_eq!(parse_chord("G").unwrap().storage_string(), "G");
        assert_eq!(parse_chord("g").unwrap().storage_string(), "g");
        assert_eq!(parse_chord("alt+pageup").unwrap().storage_string(), "alt+pageup");
        let space = parse_chord("space").unwrap();
        assert_eq!(space.key, Key::Char(' '));
        assert_eq!(space.matching, ModifierMatch::Exact(Modifiers::NONE));
        assert!(parse_chord("ctrl+").is_err());
        assert!(parse_chord("bogus").is_err());
        assert!(parse_chord("").is_err());
    }

    #[test]
    fn overrides_replace_one_slot_and_keep_unrelated_aliases() {
        let mut overrides = BTreeMap::new();
        overrides.insert(
            "view.quit@q".to_string(),
            KeyChord::exact(Key::Char('x'), Modifiers::NONE),
        );
        let map = Keymap::from_overrides(overrides);
        let r = |key: Key, mods: Modifiers| map.resolve(Context::CodeView, &InputKey::new(key, mods));
        assert_eq!(r(Key::Char('q'), Modifiers::NONE), None, "replaced binding removed");
        assert_eq!(r(Key::Char('x'), Modifiers::NONE), Some(ActionId::ViewQuit));
        assert_eq!(r(Key::Esc, Modifiers::NONE), Some(ActionId::ViewQuit), "alias kept");
        assert_eq!(map.override_count(), 1);

        // Replacing one OpenFind slot keeps the other alias.
        let map = keymap_with(&[("view.open_find@/", "ctrl+g")]);
        let r = |key: Key, mods: Modifiers| map.resolve(Context::CodeView, &InputKey::new(key, mods));
        assert_eq!(r(Key::Char('/'), Modifiers::NONE), None);
        assert_eq!(r(Key::Char('g'), CTRL), Some(ActionId::ViewOpenFind));
        assert_eq!(r(Key::Char('f'), CTRL), Some(ActionId::ViewOpenFind), "Ctrl+F slot kept");
        assert_eq!(r(Key::Char('F'), CTRL), None, "only lowercase Ctrl+F accepted by default");

        // Folded uppercase alias is replaced together with its shown slot.
        let map = keymap_with(&[("editor.copy@ctrl+c", "alt+c")]);
        let e = |key: Key, mods: Modifiers| {
            map.resolve(Context::SectionEditor, &InputKey::new(key, mods))
        };
        assert_eq!(e(Key::Char('c'), CTRL), None);
        assert_eq!(e(Key::Char('C'), CTRL), None, "folded alias replaced too");
        assert_eq!(e(Key::Char('c'), ALT), Some(ActionId::EditCopy));
        assert_eq!(e(Key::Char('c'), CTRL.plus(ALT)), None, "exact modifiers required");
    }

    #[test]
    fn override_preserves_case_and_modifier_distinctions() {
        let map = keymap_with(&[("view.select_first@g", "shift+X")]);
        let r = |key: Key, mods: Modifiers| map.resolve(Context::CodeView, &InputKey::new(key, mods));
        assert_eq!(
            r(Key::Char('X'), SHIFT),
            Some(ActionId::ViewSelectFirst),
            "captured shift+uppercase X matches"
        );
        assert_eq!(r(Key::Char('X'), Modifiers::NONE), None);
        assert_eq!(r(Key::Char('x'), SHIFT), None, "lowercase distinct");
        assert_eq!(r(Key::Char('X'), CTRL.plus(SHIFT)), None, "extra modifier rejected");
        assert_eq!(r(Key::Char('g'), Modifiers::NONE), None, "old default removed");
    }

    #[test]
    fn conflict_validation_respects_contexts_reserved_and_modifier_matching() {
        let map = Keymap::new();
        // Same-context conflict names the conflicting action and context.
        let err = map
            .validate_assignment(
                ActionId::ViewCycleTheme,
                "t",
                KeyChord::exact(Key::Char('m'), Modifiers::NONE),
            )
            .unwrap_err();
        assert!(err.contains("Comments"), "{err}");
        assert!(err.contains("code view"), "{err}");
        // Default m uses Any: even Alt+m overlaps it (serialized text differs).
        let err = map
            .validate_assignment(
                ActionId::ViewCycleTheme,
                "t",
                KeyChord::exact(Key::Char('m'), ALT),
            )
            .unwrap_err();
        assert!(err.contains("Comments"), "{err}");
        // Without(CTRL) still matches Alt+c, so Alt+c conflicts too.
        let err = map
            .validate_assignment(
                ActionId::ViewCycleTheme,
                "t",
                KeyChord::exact(Key::Char('c'), ALT),
            )
            .unwrap_err();
        assert!(err.contains("Compact"), "{err}");
        // Reserved control in the same context.
        let err = map
            .validate_assignment(
                ActionId::ViewToggleCompact,
                "c",
                KeyChord::exact(Key::Char('c'), CTRL),
            )
            .unwrap_err();
        assert!(err.contains("reserved"), "{err}");
        assert!(err.contains("rendered-text selection"), "{err}");
        // Higher-priority open-grid key and text-entry guards.
        let err = map
            .validate_assignment(
                ActionId::ViewCycleTheme,
                "t",
                KeyChord::exact(Key::Char('?'), SHIFT),
            )
            .unwrap_err();
        assert!(
            err.contains("shortcut-grid open control") || err.contains("open the shortcut grid"),
            "{err}"
        );
        let err = map
            .validate_assignment(
                ActionId::EditSave,
                "ctrl+s",
                KeyChord::exact(Key::Char('x'), Modifiers::NONE),
            )
            .unwrap_err();
        assert!(err.contains("fixed text editing"), "{err}");
        let err = map
            .validate_assignment(
                ActionId::AskScrollUp,
                "up",
                KeyChord::exact(Key::Char('x'), Modifiers::NONE),
            )
            .unwrap_err();
        assert!(err.contains("fixed chat input editing"), "{err}");
    }

    #[test]
    fn conflict_validation_allows_exclusive_context_reuse_and_rejects_overlap() {
        let map = Keymap::new();
        // AskPanel Ctrl+T and CodeView theme may share Ctrl+T (mutually
        // exclusive input owners).
        map.validate_assignment(
            ActionId::ViewCycleTheme,
            "t",
            KeyChord::exact(Key::Char('t'), CTRL),
        )
        .expect("code view and ask panel are mutually exclusive");
        let with = map.with_override(
            "view.cycle_theme@t".to_string(),
            KeyChord::exact(Key::Char('t'), CTRL),
        );
        assert_eq!(
            with.resolve(Context::CodeView, &InputKey::new(Key::Char('t'), CTRL)),
            Some(ActionId::ViewCycleTheme)
        );
        assert_eq!(
            with.resolve(Context::AskPanel, &InputKey::new(Key::Char('t'), CTRL)),
            Some(ActionId::AskTestConnection),
            "ask-panel binding unchanged"
        );
        // Command-suggestion controls partially overlap the ask panel.
        let err = map
            .validate_assignment(
                ActionId::AskClose,
                "esc",
                KeyChord::exact(Key::Tab, Modifiers::NONE),
            )
            .unwrap_err();
        assert!(err.contains("complete the highlighted command"), "{err}");
        assert!(err.contains("ask panel, command mode"), "{err}");
        // Prompt-edit Enter/Esc also overlap the ask panel.
        let err = map
            .validate_assignment(
                ActionId::AskClose,
                "esc",
                KeyChord::exact(Key::Enter, Modifiers::NONE),
            )
            .unwrap_err();
        assert!(err.contains("send the message") || err.contains("save the prompt extra"), "{err}");
    }

    #[test]
    fn grid_groups_reflect_effective_overrides_immediately() {
        let map = keymap_with(&[("view.quit@q", "x"), ("view.cycle_theme@t", "z")]);
        let groups = map.grid_groups();
        let tiles: Vec<&ShortcutTile> = groups.iter().flat_map(|g| g.tiles.iter()).collect();
        let quit = tiles.iter().find(|t| t.label == "Quit").unwrap();
        assert_eq!(quit.keys, "x / Esc");
        assert!(quit.bindings[0].overridden);
        assert!(!quit.bindings[1].overridden);
        assert_eq!(quit.bindings[0].slot, "q");
        assert_eq!(quit.bindings[1].slot, "esc");
        let theme = tiles.iter().find(|t| t.label == "Theme").unwrap();
        assert_eq!(theme.keys, "z");
        assert_eq!(theme.bindings[0].display, "z");
        assert_eq!(theme.bindings[0].default_display, "t");
    }

}

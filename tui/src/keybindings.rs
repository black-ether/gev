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
    const OTHER: Self = Self(8);

    pub const fn plus(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }

    const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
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

    fn matches(&self, input: &InputKey) -> bool {
        if self.key != input.key {
            return false;
        }
        match self.matching {
            ModifierMatch::Any => true,
            ModifierMatch::Exact(m) => input.modifiers == m,
            ModifierMatch::Contains(m) => input.modifiers.contains(m),
            ModifierMatch::Without(m) => !input.modifiers.intersects(m),
        }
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultChord {
    pub chord: KeyChord,
    pub reference: bool,
}

impl DefaultChord {
    pub const fn shown(chord: KeyChord) -> Self {
        Self {
            chord,
            reference: true,
        }
    }

    pub const fn alias(chord: KeyChord) -> Self {
        Self {
            chord,
            reference: false,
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
            Context::SettingsKeyboard => "shortcut reference",
        }
    }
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
        label: "quit the viewer",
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
        label: "move the selection up",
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
        label: "move the selection down",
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
        label: "page up",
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
        label: "page down",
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
        label: "select the first section",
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
        label: "select the last section",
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
        label: "collapse the selected section",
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
        label: "expand the selected section",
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
        label: "edit the selected section",
        group: ShortcutGroup::Editing,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Enter))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewToggleCompact),
        label: "toggle compact mode",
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
        label: "toggle the comments view",
        group: ShortcutGroup::View,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Char('m')))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewCycleTheme),
        label: "cycle the theme preset",
        group: ShortcutGroup::View,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Char('t')))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewOpenAsk),
        label: "open the ask panel",
        group: ShortcutGroup::View,
        context: Context::CodeView,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Char('a')))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewOpenFind),
        label: "open find",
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
        label: "next find match",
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
        label: "previous find match",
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
        label: "select all rows",
        group: ShortcutGroup::Selection,
        context: Context::CodeView,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('a'), CTRL)),
            DefaultChord::alias(KeyChord::contains(Key::Char('A'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewExtendSelectionUp),
        label: "extend the selection up",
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
        label: "extend the selection down",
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
        label: "delete the selected rows into a draft",
        group: ShortcutGroup::Selection,
        context: Context::CodeView,
        defaults: &[
            DefaultChord::shown(KeyChord::plain(Key::Backspace)),
            DefaultChord::shown(KeyChord::plain(Key::Delete)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::ViewScrollPageUp),
        label: "scroll the viewport up one page",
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
        label: "scroll the viewport down one page",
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
        &[DefaultChord::shown(KeyChord::contains(Key::Char('c'), CTRL))],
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
        label: "cancel the stream, or close the panel",
        group: ShortcutGroup::Ai,
        context: Context::AskPanel,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskToggleProvider),
        label: "open the provider selector",
        group: ShortcutGroup::Ai,
        context: Context::AskPanel,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('p'), CTRL)),
            DefaultChord::alias(KeyChord::contains(Key::Char('P'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskTestConnection),
        label: "test the connection (press twice to confirm)",
        group: ShortcutGroup::Ai,
        context: Context::AskPanel,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('t'), CTRL)),
            DefaultChord::alias(KeyChord::contains(Key::Char('T'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskScrollUp),
        label: "scroll the transcript up",
        group: ShortcutGroup::Navigation,
        context: Context::AskPanel,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Up))],
        reference_group: Some(ReferenceGroup {
            id: "ask.scroll",
            label: "scroll the transcript",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskScrollDown),
        label: "scroll the transcript down",
        group: ShortcutGroup::Navigation,
        context: Context::AskPanel,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::Down))],
        reference_group: Some(ReferenceGroup {
            id: "ask.scroll",
            label: "scroll the transcript",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskPageUp),
        label: "scroll the transcript up one page",
        group: ShortcutGroup::Navigation,
        context: Context::AskPanel,
        defaults: &[DefaultChord::shown(KeyChord::plain(Key::PageUp))],
        reference_group: Some(ReferenceGroup {
            id: "ask.page",
            label: "scroll the transcript by page",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::AskPageDown),
        label: "scroll the transcript down one page",
        group: ShortcutGroup::Navigation,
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
            DefaultChord::alias(KeyChord::contains(Key::Char('T'), CTRL)),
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
            DefaultChord::alias(KeyChord::contains(Key::Char('D'), CTRL)),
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
        label: "save",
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
        label: "undo",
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
        label: "redo",
        group: ShortcutGroup::Editing,
        context: Context::SectionEditor,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(
                Key::Char('z'),
                CTRL.plus(SHIFT),
            )),
            DefaultChord::shown(KeyChord::contains(Key::Char('y'), CTRL)),
            DefaultChord::alias(KeyChord::contains(Key::Char('Z'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditCopy),
        label: "copy the selection",
        group: ShortcutGroup::Clipboard,
        context: Context::SectionEditor,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('c'), CTRL)),
            DefaultChord::alias(KeyChord::contains(Key::Char('C'), CTRL)),
        ],
        reference_group: Some(ReferenceGroup {
            id: "editor.copy_cut",
            label: "copy / cut the selection",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditCut),
        label: "cut the selection",
        group: ShortcutGroup::Clipboard,
        context: Context::SectionEditor,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('x'), CTRL)),
            DefaultChord::alias(KeyChord::contains(Key::Char('X'), CTRL)),
        ],
        reference_group: Some(ReferenceGroup {
            id: "editor.copy_cut",
            label: "copy / cut the selection",
        }),
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditSelectAll),
        label: "select all text",
        group: ShortcutGroup::Selection,
        context: Context::SectionEditor,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('a'), CTRL)),
            DefaultChord::alias(KeyChord::contains(Key::Char('A'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditFind),
        label: "open find",
        group: ShortcutGroup::Find,
        context: Context::SectionEditor,
        defaults: &[
            DefaultChord::shown(KeyChord::contains(Key::Char('f'), CTRL)),
            DefaultChord::alias(KeyChord::contains(Key::Char('F'), CTRL)),
        ],
        reference_group: None,
    },
    BindingSpec {
        kind: BindingKind::Action(ActionId::EditLeave),
        label: "leave the editor (asks about unsaved changes)",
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
    // ---- Shortcut reference reserved ----
    reserved_spec(
        "return to settings",
        ShortcutGroup::Settings,
        Context::SettingsKeyboard,
        &[DefaultChord::shown(KeyChord::plain(Key::Esc))],
    ),
    reserved_spec(
        "scroll the shortcut reference",
        ShortcutGroup::Settings,
        Context::SettingsKeyboard,
        &[
            DefaultChord::shown(KeyChord::plain(Key::Up)),
            DefaultChord::shown(KeyChord::plain(Key::Down)),
        ],
    ),
    reserved_spec(
        "delete the last search character",
        ShortcutGroup::TextEntry,
        Context::SettingsKeyboard,
        &[DefaultChord::shown(KeyChord::plain(Key::Backspace))],
    ),
];

/// Resolve an input event in a context. Only configurable bindings
/// participate; reserved fixed controls return `None` and stay in
/// their owning handlers.
pub fn resolve(context: Context, input: &InputKey) -> Option<ActionId> {
    let mut best: Option<(ActionId, u16)> = None;
    for spec in BINDINGS {
        let BindingKind::Action(action) = spec.kind else {
            continue;
        };
        if spec.context != context {
            continue;
        }
        for binding in spec.defaults {
            if !binding.chord.matches(input) {
                continue;
            }
            let score = binding.chord.specificity();
            if best.is_none_or(|(_, best_score)| score > best_score) {
                best = Some((action, score));
            }
        }
    }
    best.map(|(action, _)| action)
}

/// Resolve a crossterm key event in a context.
pub fn resolve_key_event(context: Context, event: KeyEvent) -> Option<ActionId> {
    resolve(context, &InputKey::from_key_event(event))
}

/// One tile of the shortcut grid, generated from the registry
/// metadata (C3.3B).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutTile {
    pub label: &'static str,
    pub keys: String,
    pub context: &'static str,
    pub configurable: bool,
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

fn spec_keys(spec: &BindingSpec) -> String {
    let parts: Vec<String> = spec
        .shown_chords()
        .iter()
        .map(KeyChord::display)
        .collect();
    join_displays(&parts)
}

/// Build the shortcut grid's groups and tiles from `BINDINGS`
/// in table order, joining reference-group members into one
/// tile (so paired actions such as Up/Down share a tile) and
/// grouping by the registry's semantic `ShortcutGroup`.
pub fn grid_groups() -> Vec<ShortcutGridGroup> {
    struct Accum {
        group: ShortcutGroup,
        tile: ShortcutTile,
    }
    let mut accum: Vec<Accum> = Vec::new();
    let mut groups_by_ref: Vec<(&'static str, usize)> = Vec::new();
    for spec in BINDINGS {
        let keys = spec_keys(spec);
        if let Some(group) = spec.reference_group {
            if let Some(&(_, idx)) = groups_by_ref.iter().find(|(id, _)| *id == group.id) {
                if !accum[idx].tile.keys.is_empty() {
                    accum[idx].tile.keys.push_str(" / ");
                }
                accum[idx].tile.keys.push_str(&keys);
                continue;
            }
            groups_by_ref.push((group.id, accum.len()));
            accum.push(Accum {
                group: spec.group,
                tile: ShortcutTile {
                    label: group.label,
                    keys,
                    context: spec.context.label(),
                    configurable: spec.is_configurable(),
                },
            });
        } else {
            accum.push(Accum {
                group: spec.group,
                tile: ShortcutTile {
                    label: spec.label,
                    keys,
                    context: spec.context.label(),
                    configurable: spec.is_configurable(),
                },
            });
        }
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
        if spec.defaults.is_empty() {
            problems.push(format!("binding {idx}: no default chords"));
        }
        if spec.shown_chords().is_empty() {
            problems.push(format!("binding {idx}: no reference chord"));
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
        assert_eq!(ActionId::ALL.len(), 38);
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
        assert!(all.iter().any(|(g, _)| **g == ShortcutGroup::Modal));
        let contexts: Vec<&str> = all.iter().map(|(_, t)| t.context).collect();
        for ctx in [
            "code view",
            "ask panel",
            "section editor",
            "settings",
            "find bar",
            "provider selector",
            "provider form",
            "credential form",
            "manual model entry",
            "shortcut reference",
        ] {
            assert!(contexts.contains(&ctx), "missing context {ctx}");
        }
        let view = groups
            .iter()
            .find(|g| g.group == ShortcutGroup::View)
            .expect("view group");
        let quit = view
            .tiles
            .iter()
            .find(|t| t.label == "quit the viewer")
            .expect("quit tile");
        assert_eq!(quit.keys, "q / Esc");
        assert!(quit.configurable);
        assert_eq!(quit.context, "code view");
        let editing = groups
            .iter()
            .find(|g| g.group == ShortcutGroup::Editing)
            .expect("editing group");
        let redo = editing
            .tiles
            .iter()
            .find(|t| t.label == "redo")
            .expect("redo tile");
        assert_eq!(redo.keys, "Ctrl+Shift+Z / Ctrl+Y");
        let find = groups
            .iter()
            .find(|g| g.group == ShortcutGroup::Find)
            .expect("find group");
        let open_find = find
            .tiles
            .iter()
            .find(|t| t.label == "open find" && t.context == "code view")
            .expect("find tile");
        assert_eq!(open_find.keys, "/ or Ctrl+F");
        // Reserved fixed controls are present and marked as such.
        let text = groups
            .iter()
            .find(|g| g.group == ShortcutGroup::TextEntry)
            .expect("text entry group");
        let send = text
            .tiles
            .iter()
            .find(|t| t.label == "send the message")
            .expect("reserved tile");
        assert!(!send.configurable);
        assert_eq!(send.keys, "Enter");
        assert_eq!(send.context, "ask panel");
        assert!(all.iter().any(|(_, t)| !t.configurable));
        assert!(all.iter().any(|(_, t)| t.configurable));
        let theme_tiles: Vec<_> = all
            .iter()
            .filter(|(_, t)| t.label.to_lowercase().contains("theme"))
            .collect();
        assert_eq!(theme_tiles.len(), 1, "only one tile mentions theme");
        // Group order follows ShortcutGroup::ALL.
        let order: Vec<ShortcutGroup> = groups.iter().map(|g| g.group).collect();
        let mut expected = ShortcutGroup::ALL.to_vec();
        expected.retain(|g| order.contains(g));
        assert_eq!(order, expected);
    }
}

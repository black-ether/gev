//! The user-editable highlight theme for `gev`.
//!
//! At startup the viewer looks for `theme.toml` in gev's
//! own config directory: `<home>/.config/gev/theme.toml`.
//! The home directory is the first of these variables that
//! is set and non-empty: `HOME`, then `%USERPROFILE%`,
//! then `%HOMEDRIVE%` + `%HOMEPATH%`. `HOME` is the usual
//! Unix case; the other two are the variables Windows
//! actually sets — Windows does not define `HOME` as an
//! environment variable (the `$HOME` PowerShell shows is
//! a shell variable, not an exported one), so a `HOME`-only
//! lookup silently finds no home there. `%APPDATA%` is not
//! used.
//!
//! When the file is absent at startup it is created —
//! directory included — with a template that spells the
//! built-in defaults out in full and documents every
//! setting's possible values in a trailing comment block
//! (see `TEMPLATE`). Creation is best-effort and happens
//! only when the file is absent: an existing file is
//! never overwritten, and a failed creation (permissions,
//! an unusable home) just leaves the defaults in effect.
//! A file created this way does not count as the user's
//! theme for that run: the startup preset rule keys on
//! whether the file was *already there* (see `ThemeSet`),
//! so a first run still starts on `Default`. When no home
//! directory resolves, the built-in defaults — exactly
//! `Group::style()` — apply and the viewer itself says
//! nothing about that. When the file is present, its `[highlight]`
//! table overrides the defaults entry by entry:
//!
//! ```toml
//! [highlight]
//! keyword = "red"
//! comment = { color = "dark-gray", italic = true, bold = false }
//! ```
//!
//! An entry is either a colour (a name, a 0–255 integer for
//! an indexed colour, or a `#rrggbb` string) or a table with
//! `color` / `italic` / `bold` / `background` fields. The
//! `background` field (table form only, same colour grammar
//! as `color`) sets the style's background; a plain colour
//! entry carries no modifiers and no background, and a table
//! entry's missing flags are `false` and its missing
//! background is unset.
//!
//! Fallback is per entry and never panics: an unknown group
//! name is ignored, and an entry with an unknown colour or a
//! wrong-typed value — a bad `background` included — keeps
//! its default while its valid siblings still apply. Only a
//! file that does not parse as TOML at all (or whose
//! `[highlight]` is not a table) falls back wholesale — and
//! that case is flagged, so the viewer can badge it in the
//! header line.
//!
//! The same file may carry a `[ui]` table with the chrome
//! settings (`UiTheme`): `border`, `accent`, `background`,
//! `chrome_background`, `footer_hints`, and the footer
//! hint styling — `hint_key` / `hint_label` (styles for
//! the two segments of every hint badge, in the
//! `[highlight]` entry grammar) and the `[ui.hint_labels]`
//! table (replacement label text per hint id). Its fallback is
//! per entry like `[highlight]`'s, except that a `[ui]`
//! that is not a table falls back to the UI defaults alone
//! — it does not invalidate the highlight theme.
//!
//! Themes are switchable at runtime: `PresetId` names a
//! small set of complete looks (highlight styles and
//! `[ui]` chrome together) — five built in, plus `Custom`,
//! which is whatever this file resolves to. `ThemeSet`
//! holds the set and the active preset; the viewer's `t`
//! key cycles it and the look updates in real time. At
//! startup `Custom` is active when a theme file was there
//! (valid or not), `Default` otherwise — so a run with no
//! file renders exactly as before presets existed.
//!
//! While the viewer runs, the theme file is watched by
//! polling (see `app::Model::poll_theme_file`): a changed
//! file is re-resolved into the `Custom` slot — applied
//! at once when `Custom` is active, silently otherwise.
//! An edit that does not parse keeps the last good theme
//! and raises the invalid badge rather than tearing the
//! look down; deleting the file keeps the last good theme
//! too and clears the badge.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ratatui::style::{Color, Modifier, Style};
use serde::Deserialize;

use crate::highlight::Group;

/// The chrome border style, from `[ui] border`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderStyle {
    Rounded,
    Plain,
    None,
}

impl BorderStyle {
    /// The TOML spelling of this value.
    pub fn name(&self) -> &'static str {
        match self {
            BorderStyle::Rounded => "rounded",
            BorderStyle::Plain => "plain",
            BorderStyle::None => "none",
        }
    }
}

/// The footer hints' ids, the names a `[ui.hint_labels]`
/// table renames labels by. View mode shows `fold`,
/// `edit`, `save`, `compact`, `comments`, `theme`,
/// `find`, `ask`, `quit`; edit mode shows `save`,
/// `discard`, `copy`, `cut` (`save` is the same hint in
/// both). The footer builds its badges from these ids
/// (see `app`); an id not in this list is not a hint,
/// and a `hint_labels` entry naming one is ignored.
pub const HINT_IDS: [&str; 12] = [
    "fold", "edit", "save", "compact", "comments", "theme", "find", "ask", "quit", "discard",
    "copy", "cut",
];

/// The resolved `[ui]` chrome settings.
#[derive(Debug, Clone, PartialEq)]
pub struct UiTheme {
    pub border: BorderStyle,
    /// Accent colour for chrome highlights. The built-in
    /// default is `Color::LightBlue` — a clear blue that
    /// stays legible on both dark and light terminals.
    pub accent: Color,
    /// Overall background: `None` = the terminal default.
    pub background: Option<Color>,
    /// Chrome (border / footer) background: `None` = the
    /// terminal default.
    pub chrome_background: Option<Color>,
    pub footer_hints: bool,
    /// Style override for the KEY segment of every footer
    /// hint badge (the `Ctrl+S` part), painted over the
    /// badge's own style: only the fields it sets are
    /// overridden. `Style::default()` = no override, the
    /// pre-existing badge look.
    pub hint_key: Style,
    /// Style override for the LABEL segment of every
    /// footer hint badge (the `save` part), composed the
    /// same way as `hint_key`.
    pub hint_label: Style,
    /// Replacement label text per hint id, from
    /// `[ui.hint_labels]`: `(id, label)` pairs. An empty
    /// label hides that hint's label segment (the key
    /// still shows). No pairs = every hint keeps its
    /// built-in label.
    pub hint_labels: Vec<(String, String)>,
    /// Style for a find match's cells (see `crate::find`),
    /// patched over the cell's own style — the same
    /// composition as `hint_key`. The built-in default is
    /// black on yellow, the conventional find highlight,
    /// legible on every preset's background.
    pub search_match: Style,
    /// Style for the CURRENT find match's cells: the
    /// stronger partner of `search_match` (black on
    /// orange by default), so the match the viewer last
    /// jumped to stands out from the rest.
    pub search_current: Style,
    /// Style for the AI panel's thinking text (the
    /// model's reasoning, under its `▸ thinking`
    /// header): the same wholesale-entry rule as the
    /// find styles. The built-in default is a readable
    /// mid gray (`#9a9a9a`) with italic — deliberately
    /// NOT the deepest dim (the first cut painted it
    /// dark gray with the DIM modifier and it was too
    /// dark to read on a real terminal). It stays
    /// distinct from answer text, which is unstyled,
    /// by colour and italic both.
    pub thinking: Style,
}

impl UiTheme {
    /// The replacement label for a hint id, when the
    /// theme renames one. `Some("")` means the label is
    /// hidden; `None` means the hint keeps its built-in
    /// label.
    pub fn hint_label_text(&self, id: &str) -> Option<&str> {
        self.hint_labels
            .iter()
            .find(|(k, _)| k == id)
            .map(|(_, v)| v.as_str())
    }
}

impl Default for UiTheme {
    fn default() -> UiTheme {
        UiTheme {
            border: BorderStyle::Rounded,
            accent: Color::LightBlue,
            background: None,
            chrome_background: None,
            footer_hints: true,
            hint_key: Style::default(),
            hint_label: Style::default(),
            hint_labels: Vec::new(),
            search_match: Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow),
            search_current: Style::default()
                .fg(Color::Black)
                .bg(Color::Rgb(0xff, 0xa5, 0x00)),
            thinking: Style::default()
                .fg(Color::Rgb(0x9a, 0x9a, 0x9a))
                .add_modifier(Modifier::ITALIC),
        }
    }
}

/// A resolved highlight theme: one `Style` per `Group`,
/// indexed by `Group::index`, plus the `[ui]` settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    styles: [Style; 10],
    ui: UiTheme,
}

impl Theme {
    /// The built-in defaults: exactly `Group::style()` for
    /// every group, so a run with no theme file renders
    /// byte-identically to before themes existed.
    pub fn built_in() -> Theme {
        let mut styles = [Style::default(); 10];
        for group in Group::ALL {
            styles[group.index()] = group.style();
        }
        Theme {
            styles,
            ui: UiTheme::default(),
        }
    }

    /// The resolved `[ui]` chrome settings.
    pub fn ui(&self) -> &UiTheme {
        &self.ui
    }

    /// The resolved style of one group.
    pub fn style(&self, group: Group) -> Style {
        self.styles[group.index()]
    }

    /// A one-line description of one group's style, in
    /// the textual vocabulary `docs/tui/THEME.md`
    /// documents for an entry: `magenta`,
    /// `dark-gray + italic`, `default`, `indexed(196)`,
    /// `#ff0000 + bold`, …
    pub fn describe(&self, group: Group) -> String {
        describe_style(self.style(group))
    }
}

impl Default for Theme {
    fn default() -> Theme {
        Theme::built_in()
    }
}

/// A theme plus where it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedTheme {
    pub theme: Theme,
    /// The theme file the theme was loaded from, when one
    /// was consulted (`None` = built-in defaults, no file).
    pub source: Option<PathBuf>,
    /// The file existed but could not be parsed at all, so
    /// `theme` is entirely the defaults. The viewer badges
    /// this once in its header line.
    pub invalid: bool,
    /// When no file was loaded (`source` is `None`): the
    /// path that was checked and held no theme file, so
    /// `ThemeSet` can still name it as the Custom source.
    /// `None` here means no home directory could be
    /// resolved at all, so there was nowhere to look.
    /// Meaningless when `source` is `Some`.
    pub checked_path: Option<PathBuf>,
}

impl LoadedTheme {
    /// The no-file outcome: built-in defaults, no source,
    /// and no path was (or could be) checked.
    pub fn built_in() -> LoadedTheme {
        LoadedTheme {
            theme: Theme::built_in(),
            source: None,
            invalid: false,
            checked_path: None,
        }
    }
}

/// A named, complete look the viewer can switch between
/// at runtime: highlight styles and `[ui]` chrome as one
/// value. Five presets are built in; `Custom` is whatever
/// the user's theme file resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetId {
    Default,
    Midnight,
    Contrast,
    Bare,
    Matrix,
    Custom,
}

impl PresetId {
    /// The preset's name, as the status line spells it
    /// (and as `state.toml` stores it).
    pub fn name(self) -> &'static str {
        match self {
            PresetId::Default => "Default",
            PresetId::Midnight => "Midnight",
            PresetId::Contrast => "Contrast",
            PresetId::Bare => "Bare",
            PresetId::Matrix => "Matrix",
            PresetId::Custom => "Custom",
        }
    }

    /// The preset named `name` (the inverse of `name`),
    /// or `None` when the name is not a preset. Used by
    /// the persisted state file (see `crate::state`),
    /// whose `preset` field is written with `name`'s
    /// spelling — an unknown name there is ignored, never
    /// an error.
    pub fn from_name(name: &str) -> Option<PresetId> {
        PresetId::ORDER.iter().copied().find(|p| p.name() == name)
    }

    /// The `t` key's cycle order.
    pub const ORDER: [PresetId; 6] = [
        PresetId::Default,
        PresetId::Midnight,
        PresetId::Contrast,
        PresetId::Bare,
        PresetId::Matrix,
        PresetId::Custom,
    ];

    /// The built-in theme of a preset; `None` for `Custom`,
    /// whose theme comes from the theme file instead.
    pub fn builtin_theme(self) -> Option<Theme> {
        match self {
            PresetId::Default => Some(Theme::built_in()),
            PresetId::Midnight => Some(midnight_theme()),
            PresetId::Contrast => Some(contrast_theme()),
            PresetId::Bare => Some(bare_theme()),
            PresetId::Matrix => Some(matrix_theme()),
            PresetId::Custom => None,
        }
    }
}

/// Midnight: a tinted dark look — deep ink backgrounds
/// under lightened syntax colours, so it exercises the
/// background support the other presets leave unset.
fn midnight_theme() -> Theme {
    let ink = Color::Rgb(0x0f, 0x11, 0x1a);
    let panel = Color::Rgb(0x17, 0x1a, 0x2b);
    let accent = Color::Rgb(0x7a, 0xa2, 0xf7);
    let mut theme = Theme::built_in();
    theme.styles[Group::Keyword.index()] = Style::default().fg(Color::LightMagenta);
    theme.styles[Group::String.index()] = Style::default().fg(Color::LightGreen);
    // The default's dark-gray comment would sink into the
    // ink; gray keeps it quiet but legible.
    theme.styles[Group::Comment.index()] = Style::default()
        .fg(Color::Gray)
        .add_modifier(Modifier::ITALIC);
    theme.styles[Group::Function.index()] = Style::default().fg(accent);
    theme.styles[Group::Type.index()] = Style::default().fg(Color::LightYellow);
    theme.styles[Group::Constant.index()] = Style::default().fg(Color::LightCyan);
    theme.styles[Group::Property.index()] = Style::default().fg(Color::LightBlue);
    theme.styles[Group::Tag.index()] = Style::default().fg(Color::LightRed);
    theme.ui = UiTheme {
        border: BorderStyle::Rounded,
        accent,
        background: Some(ink),
        chrome_background: Some(panel),
        footer_hints: true,
        ..UiTheme::default()
    };
    theme
}

/// Contrast: high-contrast legibility — the vivid light
/// variant of every named colour, bold keywords, chrome
/// on, no background tints (the contrast is carried by
/// the foregrounds).
fn contrast_theme() -> Theme {
    let mut theme = Theme::built_in();
    theme.styles[Group::Keyword.index()] = Style::default()
        .fg(Color::LightMagenta)
        .add_modifier(Modifier::BOLD);
    theme.styles[Group::String.index()] = Style::default().fg(Color::LightGreen);
    theme.styles[Group::Comment.index()] = Style::default()
        .fg(Color::Gray)
        .add_modifier(Modifier::ITALIC);
    theme.styles[Group::Function.index()] = Style::default().fg(Color::LightBlue);
    theme.styles[Group::Type.index()] = Style::default().fg(Color::LightYellow);
    theme.styles[Group::Constant.index()] = Style::default().fg(Color::LightCyan);
    theme.styles[Group::Property.index()] = Style::default().fg(Color::White);
    theme.styles[Group::Variable.index()] = Style::default().fg(Color::White);
    theme.styles[Group::Operator.index()] = Style::default().fg(Color::White);
    theme.styles[Group::Tag.index()] = Style::default().fg(Color::LightRed);
    theme.ui = UiTheme {
        border: BorderStyle::Rounded,
        accent: Color::Yellow,
        background: None,
        chrome_background: None,
        footer_hints: true,
        ..UiTheme::default()
    };
    theme
}

/// Matrix: Jojo's own theme, promoted to a built-in —
/// green-on-dark terminal flavour: white bold keywords
/// and variables, green bold functions, a green accent,
/// and no frame (border `none`), hints on. The values
/// are exactly the ones from his theme file.
fn matrix_theme() -> Theme {
    let mut theme = Theme::built_in();
    theme.styles[Group::Keyword.index()] = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    theme.styles[Group::String.index()] = Style::default().fg(Color::Gray);
    theme.styles[Group::Comment.index()] = Style::default()
        .fg(Color::DarkGray)
        .add_modifier(Modifier::ITALIC);
    theme.styles[Group::Function.index()] = Style::default()
        .fg(Color::Green)
        .add_modifier(Modifier::BOLD);
    theme.styles[Group::Type.index()] = Style::default().fg(Color::LightGreen);
    theme.styles[Group::Constant.index()] = Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD);
    theme.styles[Group::Property.index()] = Style::default().fg(Color::LightBlue);
    theme.styles[Group::Variable.index()] = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    theme.styles[Group::Operator.index()] = Style::default();
    theme.styles[Group::Tag.index()] = Style::default().fg(Color::Red);
    theme.ui = UiTheme {
        border: BorderStyle::None,
        accent: Color::Green,
        background: None,
        chrome_background: None,
        footer_hints: true,
        ..UiTheme::default()
    };
    theme
}

/// Bare: the pre-chrome look — the default syntax colours
/// with no frame and no footer hints, so a footer row
/// renders only when a status message does, exactly as
/// before the chrome pass.
fn bare_theme() -> Theme {
    let mut theme = Theme::built_in();
    theme.ui = UiTheme {
        border: BorderStyle::None,
        footer_hints: false,
        ..UiTheme::default()
    };
    theme
}

/// The switchable theme set the viewer holds: the five
/// built-in presets plus the `Custom` slot (the theme
/// file's latest resolution), and which preset is active.
///
/// Startup selection (from `from_loaded`): `Custom` when
/// a theme file was there at startup — valid or not, so
/// the invalid-file badge behaviour is unchanged — and
/// `Default` otherwise. A preset remembered from the
/// last run (see `crate::state`) may then replace that
/// selection through `try_set_active`.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeSet {
    active: PresetId,
    /// The theme `Custom` renders: the file's resolution,
    /// or the last good one while the current file is
    /// invalid (the live-reload rule; see
    /// `note_custom_reloaded`).
    custom_theme: Theme,
    /// The theme file's current state does not parse, so
    /// `Custom` is showing `custom_theme` under the
    /// invalid badge.
    custom_invalid: bool,
    /// The theme file's path, when one could be resolved
    /// (the file itself may or may not be there).
    custom_path: Option<PathBuf>,
    /// A theme file was there at startup or has appeared
    /// since: `Custom` is part of the `t` cycle. Once true
    /// this stays true — a deleted file leaves `Custom`
    /// in the cycle, rendering its last good theme.
    custom_available: bool,
}

impl ThemeSet {
    /// Build the set from the startup load: the loaded
    /// theme becomes the `Custom` slot.
    pub fn from_loaded(loaded: &LoadedTheme) -> ThemeSet {
        let available = loaded.source.is_some();
        ThemeSet {
            active: if available {
                PresetId::Custom
            } else {
                PresetId::Default
            },
            custom_theme: loaded.theme.clone(),
            custom_invalid: loaded.invalid,
            custom_path: loaded
                .source
                .clone()
                .or_else(|| loaded.checked_path.clone()),
            custom_available: available,
        }
    }

    /// The active preset.
    pub fn active(&self) -> PresetId {
        self.active
    }

    /// Whether `Custom` is part of the cycle (a theme
    /// file was there at startup or has appeared since).
    pub fn custom_available(&self) -> bool {
        self.custom_available
    }

    /// The theme file's path, when one could be resolved.
    pub fn custom_path(&self) -> Option<&Path> {
        self.custom_path.as_deref()
    }

    /// The theme the active preset renders.
    pub fn active_theme(&self) -> Theme {
        match self.active {
            PresetId::Custom => self.custom_theme.clone(),
            preset => preset
                .builtin_theme()
                .expect("a built-in preset always has a theme"),
        }
    }

    /// The header-badge condition: only `Custom` can be
    /// invalid, and only while it is active.
    pub fn active_invalid(&self) -> bool {
        self.active == PresetId::Custom && self.custom_invalid
    }

    /// Set the active preset directly — the persisted
    /// state restore at startup (see `crate::state`).
    /// `Custom` applies only when a theme file is
    /// available: without one it is not in the cycle, so
    /// a stored `Custom` falls back to whatever startup
    /// selected. Returns whether the preset is the active
    /// one after the call.
    pub fn try_set_active(&mut self, preset: PresetId) -> bool {
        if preset == PresetId::Custom && !self.custom_available {
            return false;
        }
        self.active = preset;
        true
    }

    /// Advance to the next preset in `PresetId::ORDER`,
    /// skipping `Custom` when no theme file is available,
    /// and return the preset landed on.
    pub fn cycle_next(&mut self) -> PresetId {
        let order = PresetId::ORDER;
        let cur = order
            .iter()
            .position(|p| *p == self.active)
            .expect("the active preset is in the cycle order");
        for step in 1..=order.len() {
            let next = order[(cur + step) % order.len()];
            if next == PresetId::Custom && !self.custom_available {
                continue;
            }
            self.active = next;
            return next;
        }
        self.active // Unreachable: Default is never skipped.
    }

    /// Absorb a fresh resolution of the theme file (the
    /// live-reload path: the file appeared, or its content
    /// changed). A valid resolution replaces the Custom
    /// theme and clears the invalid flag; an invalid one
    /// keeps the last good theme and sets the flag — a
    /// half-typed edit in the user's editor must not tear
    /// the look down to the defaults mid-session. Either
    /// way the file's existence puts (or keeps) `Custom`
    /// in the cycle. Returns whether the Custom slot's
    /// rendered state (theme, flag, availability) changed.
    pub fn note_custom_reloaded(&mut self, loaded: &LoadedTheme) -> bool {
        let before = (
            self.custom_theme.clone(),
            self.custom_invalid,
            self.custom_available,
        );
        self.custom_available = true;
        if let Some(path) = &loaded.source {
            self.custom_path = Some(path.clone());
        }
        if loaded.invalid {
            self.custom_invalid = true;
        } else {
            self.custom_theme = loaded.theme.clone();
            self.custom_invalid = false;
        }
        (
            self.custom_theme.clone(),
            self.custom_invalid,
            self.custom_available,
        ) != before
    }

    /// Absorb the theme file's deletion: the last good
    /// theme stays (and `Custom` stays in the cycle — it
    /// was there), only the invalid flag clears, since the
    /// thing that did not parse is gone. Returns whether
    /// the rendered state changed.
    pub fn note_custom_deleted(&mut self) -> bool {
        let changed = self.custom_invalid;
        self.custom_invalid = false;
        changed
    }
}

/// The user's home directory under a given environment
/// lookup. The chain itself lives engine-side
/// (`crate::ai_engine::paths`, A6c-3 / D-A6c-3); this
/// wrapper — like the other `*_with` wrappers below —
/// delegates, so every existing call site and the A2
/// characterization pins resolve exactly as before.
/// Production resolves whole file paths through the
/// wrappers below; the home-only step is driven
/// directly by the pins, so it is test-facing.
#[cfg(test)]
fn home_dir_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    crate::ai_engine::paths::home_dir_with(get)
}

/// The theme file's path under a given environment lookup:
/// `<home>/.config/gev/theme.toml`, or `None` when no home
/// directory resolves (then there is nowhere to look, and
/// the defaults apply). Delegates to
/// `crate::ai_engine::paths`.
fn theme_path_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    crate::ai_engine::paths::theme_path_with(get)
}

/// The theme file's path: `<home>/.config/gev/theme.toml`
/// with the home directory resolved as `home_dir_with`
/// describes. This deliberately does NOT derive from
/// `rrg::tier2::user_profile_dir()`: that library helper is
/// `HOME`-only by design on its side, which on Windows
/// silently resolves to nothing and would leave a valid
/// theme file invisible.
pub fn theme_path() -> Option<PathBuf> {
    theme_path_with(&|name| std::env::var_os(name))
}

/// The persisted viewer-state file's path under a given
/// environment lookup: `<home>/.config/gev/state.toml` —
/// beside the theme file, under the same home resolution.
/// Delegates to `crate::ai_engine::paths`.
fn state_path_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    crate::ai_engine::paths::state_path_with(get)
}

/// The persisted viewer-state file's path (see
/// `crate::state`): `<home>/.config/gev/state.toml`, or
/// `None` when no home directory resolves (then nothing
/// is persisted and every run starts by the ordinary
/// rules).
pub fn state_path() -> Option<PathBuf> {
    state_path_with(&|name| std::env::var_os(name))
}

/// The path of a named file in gev's config directory
/// (`<home>/.config/gev/<name>`) under a given
/// environment lookup — the shared resolution the AI
/// config (`crate::ai`) uses for `ai.toml`, so every
/// config file follows the same home chain. Delegates
/// to `crate::ai_engine::paths`.
fn config_file_path_with(
    get: &dyn Fn(&str) -> Option<OsString>,
    name: &str,
) -> Option<PathBuf> {
    crate::ai_engine::paths::config_file_path_with(get, name)
}

/// `config_file_path_with` under the real environment.
pub fn config_file_path(name: &str) -> Option<PathBuf> {
    config_file_path_with(&|n| std::env::var_os(n), name)
}

/// Load the theme from its default location. A missing
/// file is the ordinary no-theme case, not an error —
/// and at startup it is created from `TEMPLATE` (see
/// `load_startup`).
pub fn load() -> LoadedTheme {
    load_with(&|name| std::env::var_os(name))
}

/// `load` over an injectable environment lookup.
fn load_with(get: &dyn Fn(&str) -> Option<OsString>) -> LoadedTheme {
    match theme_path_with(get) {
        Some(path) => load_startup(&path),
        None => LoadedTheme::built_in(),
    }
}

/// The startup load from the resolved path. An existing
/// file loads exactly as `load_from_path` loads it. A
/// missing file is created from the template first
/// (best-effort), but the run still proceeds on the
/// built-in defaults with no source: the file was not
/// there when the user arrived, so it does not count as
/// their theme — the startup preset stays `Default`, and
/// `Custom` joins the cycle only through the live-reload
/// poll once the file is edited, like any file that
/// appears mid-run. (Loading the just-created file here
/// instead would mislabel the template as `Custom`.)
fn load_startup(path: &Path) -> LoadedTheme {
    if path.exists() {
        return load_from_path(path);
    }
    create_template_file(path);
    LoadedTheme {
        theme: Theme::built_in(),
        source: None,
        invalid: false,
        checked_path: Some(path.to_path_buf()),
    }
}

/// Write the template theme file (and its directory) at
/// `path`. Best-effort by construction: every step's
/// failure is swallowed, because a theme file must never
/// block or crash startup. Creation goes through the
/// persistence mechanism's `create_new_file` primitive
/// (A6c-3): an existing file is never overwritten, even
/// if one appears concurrently — creation happens only
/// into absence — and a write that fails partway
/// removes the partial file, so a later start retries
/// the creation instead of treating a truncated
/// template as the user's file (A6c-1's hardening,
/// observable from this adoption; the hand-rolled
/// `create_new` sequence it replaces left the partial
/// in place).
fn create_template_file(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = crate::ai_engine::persist::create_new_file(path, TEMPLATE.as_bytes());
}

/// The template written when no theme file exists: the
/// built-in defaults spelled out in full — every
/// `[highlight]` group and the whole `[ui]` table, in
/// forms the loader accepts, so the file parses back to
/// exactly `Theme::built_in()` (a test pins this) —
/// followed by a comment block documenting every
/// setting's possible values. The `hint_key` /
/// `hint_label` / `hint_labels` entries are present but
/// commented out: uncommenting them is how a user opts
/// into styling the footer hint badges.
const TEMPLATE: &str = r##"# gev theme — the built-in defaults, spelled out.
#
# This file was created automatically because no theme
# file existed. Edit any entry and the viewer picks the
# change up live while it runs; delete the file and it
# is recreated, again with these defaults, on the next
# run. A value that does not parse keeps its default
# while its valid siblings still apply — nothing here
# can break the viewer. Every setting's possible values
# are listed in the comment block at the end of this
# file.

[highlight]
keyword = "magenta"
string = "green"
comment = { color = "dark-gray", italic = true }
function = "blue"
type = "yellow"
constant = "cyan"
property = "light-blue"
variable = "default"
operator = "default"
tag = "red"

[ui]
border = "rounded"
accent = "light-blue"
background = "default"
chrome_background = "default"
footer_hints = true
search_match = { color = "black", background = "yellow" }
search_current = { color = "black", background = "#ffa500" }
thinking = { color = "#9a9a9a", italic = true }
# hint_key = { color = "black", bold = true }
# hint_label = "black"
# [ui.hint_labels]
# quit = "exit"

# ── Possible values ────────────────────────────────────
#
# Colours (anywhere a colour is accepted):
#   a name: black, red, green, yellow, blue, magenta,
#     cyan, gray, dark-gray, light-red, light-green,
#     light-yellow, light-blue, light-magenta,
#     light-cyan, white — or "default", the terminal's
#     own colour (no colour of ours);
#   an integer 0–255: an indexed (256-colour palette)
#     colour, e.g. keyword = 196;
#   a "#rrggbb" string: an RGB colour, e.g. "#ff8800".
#   Names are case-insensitive.
#
# A [highlight] entry is either a colour on its own
# (keyword = "red") or a table:
#   { color = <colour>, bold = true/false,
#     italic = true/false, background = <colour> }
# A bare colour carries no modifiers and no background;
# a table's missing flags are false and its missing
# background is unset. "background" exists only in the
# table form.
#
# [ui] settings:
#   border = "rounded" | "plain" | "none"
#   accent = a colour (but not "default")
#   background, chrome_background = a colour, or
#     "default" for the terminal's own background
#   footer_hints = true | false — show the hint badges
#     in the footer row
#   search_match, search_current = styles for the find
#     feature's matches: an ordinary match, and the
#     current one (the match the viewer last jumped
#     to). Each takes the same forms as a [highlight]
#     entry — a colour on its own, or a { color, bold,
#     italic, background } table — and is painted over
#     the matched cells' own style, overriding only
#     the fields it sets. Examples:
#       search_match = { color = "black", background = "yellow" }
#       search_current = { color = "black", background = "#ffa500" }
#   thinking = a style for the AI panel's thinking
#     text (the model's reasoning): the same entry
#     forms, painted over the panel's plain text. The
#     default is a readable mid gray with italic —
#     restyle it like any other entry:
#       thinking = { color = "#9a9a9a", italic = true }
#   hint_key, hint_label = a style for the two segments
#     of every footer hint badge: the key segment
#     (e.g. "Ctrl+S") and the label segment (e.g.
#     "save"). Each takes the same forms as a
#     [highlight] entry — a colour on its own, or a
#     { color, bold, italic, background } table — and
#     is painted over the badge's own style (black on
#     the accent colour), overriding only the fields it
#     sets. Examples:
#       hint_key = { color = "black", bold = true }
#       hint_label = "dark-gray"
#   [ui.hint_labels] — a table renaming the badges'
#     label text, one entry per hint:
#       [ui.hint_labels]
#       quit = "exit"
#     Hint ids: fold, edit, save, compact, comments,
#     theme, find, quit (view mode); save, discard,
#     copy, cut (edit mode). An empty string ("")
#     hides that hint's
#     label — the key still shows. The keys themselves
#     always name the real bindings; only the label
#     text changes.
#
# Presets: the viewer ships complete named looks —
# Default, Midnight, Contrast, Bare, Matrix, Custom —
# and the `t` key cycles them in view mode. This file
# is the Custom preset.
"##;

/// Load the theme from an explicit path (the injectable
/// core the tests use, so no test ever touches the real
/// `$HOME`). A nonexistent path is the no-file case.
pub fn load_from_path(path: &Path) -> LoadedTheme {
    match std::fs::read_to_string(path) {
        Ok(text) => load_from_str(&text, Some(path.to_path_buf())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => LoadedTheme {
            theme: Theme::built_in(),
            source: None,
            invalid: false,
            checked_path: Some(path.to_path_buf()),
        },
        // The file is there but unreadable: surface it like
        // an unparseable file rather than failing silently.
        Err(_) => LoadedTheme {
            theme: Theme::built_in(),
            source: Some(path.to_path_buf()),
            invalid: true,
            checked_path: None,
        },
    }
}

/// Parse a theme from TOML text (the other injectable core).
/// Never panics: any content yields some `LoadedTheme`.
pub fn load_from_str(text: &str, source: Option<PathBuf>) -> LoadedTheme {
    let invalid_source = source.clone();
    let invalid = move || LoadedTheme {
        theme: Theme::built_in(),
        source: invalid_source.clone(),
        invalid: true,
        checked_path: None,
    };
    let raw: RawFile = match toml::from_str(text) {
        Ok(raw) => raw,
        Err(_) => return invalid(),
    };
    let mut loaded = LoadedTheme {
        theme: Theme::built_in(),
        source,
        invalid: false,
        checked_path: None,
    };
    if let Some(highlight) = raw.highlight {
        let Some(table) = highlight.as_table() else {
            return invalid();
        };
        for (name, entry) in table {
            let Some(group) = Group::from_name(name) else {
                continue; // Unknown group name: ignore the entry.
            };
            if let Some(style) = parse_entry(entry) {
                loaded.theme.styles[group.index()] = style;
            }
            // An entry that does not parse keeps its default;
            // its siblings are unaffected.
        }
    }
    // A parseable file with no [highlight] table simply
    // overrides nothing. A [ui] that is not a table falls
    // back to the UI defaults alone (unlike [highlight],
    // whose non-table form invalidates the whole file):
    // the UI settings stay at their defaults and the
    // highlight overrides above still apply.
    if let Some(ui) = raw.ui {
        if let Some(table) = ui.as_table() {
            loaded.theme.ui = parse_ui(table);
        }
    }
    loaded
}

/// The raw file shape: only `[highlight]` and `[ui]` are
/// read, and both are kept as generic values so one bad
/// entry cannot fail the whole file's deserialization.
#[derive(Deserialize)]
struct RawFile {
    highlight: Option<toml::Value>,
    ui: Option<toml::Value>,
}

/// Parse the `[ui]` table over the defaults: unknown keys
/// are ignored, and a field with a wrong-typed or invalid
/// value keeps its default while its valid siblings apply.
fn parse_ui(table: &toml::value::Table) -> UiTheme {
    let mut ui = UiTheme::default();
    for (name, value) in table {
        match name.as_str() {
            "border" => {
                if let Some(border) = parse_border(value) {
                    ui.border = border;
                }
            }
            // An accent must be an actual colour: "default"
            // names no colour, so it falls back like any
            // other invalid value.
            "accent" => {
                if let Some(Colour::Set(c)) = parse_colour(value) {
                    ui.accent = c;
                }
            }
            // For the backgrounds, "default" (or a missing
            // entry) means the terminal default: unset.
            "background" => match parse_colour(value) {
                Some(Colour::Set(c)) => ui.background = Some(c),
                Some(Colour::Default) => ui.background = None,
                None => {}
            },
            "chrome_background" => match parse_colour(value) {
                Some(Colour::Set(c)) => ui.chrome_background = Some(c),
                Some(Colour::Default) => ui.chrome_background = None,
                None => {}
            },
            "footer_hints" => {
                if let toml::Value::Boolean(b) = value {
                    ui.footer_hints = *b;
                }
            }
            // The badge segment styles take exactly the
            // [highlight] entry grammar (a colour on its
            // own, or a { color, bold, italic, background }
            // table): `parse_entry` is shared, and a
            // malformed entry keeps the no-override default
            // like any other bad [ui] value.
            "hint_key" => {
                if let Some(style) = parse_entry(value) {
                    ui.hint_key = style;
                }
            }
            "hint_label" => {
                if let Some(style) = parse_entry(value) {
                    ui.hint_label = style;
                }
            }
            // The find styles take the same entry grammar;
            // unlike the badge segments they REPLACE the
            // default wholesale (there is no "no override"
            // state — a search always renders somehow), so
            // a parsed entry becomes the style, and a
            // malformed one keeps the built-in default.
            "search_match" => {
                if let Some(style) = parse_entry(value) {
                    ui.search_match = style;
                }
            }
            "search_current" => {
                if let Some(style) = parse_entry(value) {
                    ui.search_current = style;
                }
            }
            // The AI thinking style takes the same entry
            // grammar and the same wholesale rule.
            "thinking" => {
                if let Some(style) = parse_entry(value) {
                    ui.thinking = style;
                }
            }
            // The label renames: a table of hint id ->
            // replacement text. Unknown ids and non-string
            // labels are ignored per entry; a non-table
            // value leaves the overrides empty.
            "hint_labels" => {
                if let Some(table) = value.as_table() {
                    for (id, label) in table {
                        if !HINT_IDS.contains(&id.as_str()) {
                            continue;
                        }
                        if let toml::Value::String(s) = label {
                            ui.hint_labels.push((id.clone(), s.clone()));
                        }
                    }
                }
            }
            _ => {} // Unknown key: ignore it.
        }
    }
    ui
}

fn parse_border(value: &toml::Value) -> Option<BorderStyle> {
    let toml::Value::String(s) = value else {
        return None;
    };
    match s.trim().to_lowercase().as_str() {
        "rounded" => Some(BorderStyle::Rounded),
        "plain" => Some(BorderStyle::Plain),
        "none" => Some(BorderStyle::None),
        _ => None,
    }
}

/// One parsed colour: a ratatui colour plus nothing else —
/// descriptions are re-derived from the finished `Style`.
enum Colour {
    /// `default`: no foreground (the terminal's own).
    Default,
    Set(Color),
}

fn named_colour(name: &str) -> Option<Colour> {
    use Colour::Set;
    Some(match name {
        "default" => Colour::Default,
        "black" => Set(Color::Black),
        "red" => Set(Color::Red),
        "green" => Set(Color::Green),
        "yellow" => Set(Color::Yellow),
        "blue" => Set(Color::Blue),
        "magenta" => Set(Color::Magenta),
        "cyan" => Set(Color::Cyan),
        "gray" => Set(Color::Gray),
        "dark-gray" => Set(Color::DarkGray),
        "light-red" => Set(Color::LightRed),
        "light-green" => Set(Color::LightGreen),
        "light-yellow" => Set(Color::LightYellow),
        "light-blue" => Set(Color::LightBlue),
        "light-magenta" => Set(Color::LightMagenta),
        "light-cyan" => Set(Color::LightCyan),
        "white" => Set(Color::White),
        _ => return None,
    })
}

/// Parse a colour written as a string: a name, or `#rrggbb`.
fn parse_colour_str(text: &str) -> Option<Colour> {
    let text = text.trim().to_lowercase();
    if let Some(hex) = text.strip_prefix('#') {
        if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
            return Some(Colour::Set(Color::Rgb(byte(0)?, byte(2)?, byte(4)?)));
        }
        return None;
    }
    named_colour(&text)
}

/// Parse a colour written as a TOML value: a string (name or
/// `#rrggbb`) or an integer in `0..=255` (indexed colour).
fn parse_colour(value: &toml::Value) -> Option<Colour> {
    match value {
        toml::Value::String(s) => parse_colour_str(s),
        toml::Value::Integer(i) => u8::try_from(*i)
            .ok()
            .map(|n| Colour::Set(Color::Indexed(n))),
        _ => None,
    }
}

/// Parse one `[highlight]` entry into a full style. `None`
/// when the entry is malformed in any way — the caller then
/// keeps the group's default.
fn parse_entry(value: &toml::Value) -> Option<Style> {
    match value {
        // A bare colour: that colour, no modifiers, no
        // background.
        toml::Value::String(_) | toml::Value::Integer(_) => {
            let colour = parse_colour(value)?;
            Some(style_of(colour, None, false, false))
        }
        toml::Value::Table(table) => {
            let colour = match table.get("color") {
                Some(v) => parse_colour(v)?,
                None => Colour::Default,
            };
            // A bad background invalidates the whole entry,
            // exactly like a bad `color` or flag: the caller
            // keeps the group's default.
            let background = match table.get("background") {
                Some(v) => Some(parse_colour(v)?),
                None => None,
            };
            let flag = |key: &str| -> Option<bool> {
                match table.get(key) {
                    Some(toml::Value::Boolean(b)) => Some(*b),
                    None => Some(false),
                    Some(_) => None,
                }
            };
            Some(style_of(colour, background, flag("italic")?, flag("bold")?))
        }
        _ => None,
    }
}

fn style_of(colour: Colour, background: Option<Colour>, italic: bool, bold: bool) -> Style {
    let mut style = Style::default();
    if let Colour::Set(c) = colour {
        style = style.fg(c);
    }
    // `background = "default"` names no colour, so — like a
    // default foreground — it leaves the field unset.
    if let Some(Colour::Set(c)) = background {
        style = style.bg(c);
    }
    if italic {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    style
}

/// Describe one colour slot in the textual vocabulary
/// of `Theme::describe`; an unset (or reset) slot is
/// `default`.
fn describe_colour(colour: Option<Color>) -> String {
    match colour {
        None => "default".to_string(),
        Some(Color::Reset) => "default".to_string(),
        Some(Color::Black) => "black".to_string(),
        Some(Color::Red) => "red".to_string(),
        Some(Color::Green) => "green".to_string(),
        Some(Color::Yellow) => "yellow".to_string(),
        Some(Color::Blue) => "blue".to_string(),
        Some(Color::Magenta) => "magenta".to_string(),
        Some(Color::Cyan) => "cyan".to_string(),
        Some(Color::Gray) => "gray".to_string(),
        Some(Color::DarkGray) => "dark-gray".to_string(),
        Some(Color::LightRed) => "light-red".to_string(),
        Some(Color::LightGreen) => "light-green".to_string(),
        Some(Color::LightYellow) => "light-yellow".to_string(),
        Some(Color::LightBlue) => "light-blue".to_string(),
        Some(Color::LightMagenta) => "light-magenta".to_string(),
        Some(Color::LightCyan) => "light-cyan".to_string(),
        Some(Color::White) => "white".to_string(),
        Some(Color::Indexed(n)) => format!("indexed({n})"),
        Some(Color::Rgb(r, g, b)) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

/// Describe a style in the textual vocabulary of
/// `Theme::describe`: the foreground, then
/// `on <background>` when a background is set, then the
/// modifiers — `dark-gray on #1a1a2e + italic`, `red`, …
fn describe_style(style: Style) -> String {
    let mut out = describe_colour(style.fg);
    if let Some(bg) = style.bg {
        out.push_str(&format!(" on {}", describe_colour(Some(bg))));
    }
    if style.add_modifier.contains(Modifier::ITALIC) {
        out.push_str(" + italic");
    }
    if style.add_modifier.contains(Modifier::BOLD) {
        out.push_str(" + bold");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(text: &str) -> LoadedTheme {
        load_from_str(text, Some(PathBuf::from("/tmp/theme.toml")))
    }

    #[test]
    fn string_form_entry_parses() {
        let loaded = load("[highlight]\nkeyword = \"red\"\n");
        assert!(!loaded.invalid);
        assert_eq!(
            loaded.theme.style(Group::Keyword),
            Style::default().fg(Color::Red)
        );
        assert_eq!(loaded.theme.describe(Group::Keyword), "red");
    }

    #[test]
    fn table_form_entry_parses_color_italic_bold() {
        let loaded = load(
            "[highlight]\ncomment = { color = \"light-green\", italic = true, bold = true }\n",
        );
        assert!(!loaded.invalid);
        let expected = Style::default()
            .fg(Color::LightGreen)
            .add_modifier(Modifier::ITALIC)
            .add_modifier(Modifier::BOLD);
        assert_eq!(loaded.theme.style(Group::Comment), expected);
        assert_eq!(
            loaded.theme.describe(Group::Comment),
            "light-green + italic + bold"
        );
    }

    #[test]
    fn per_entry_override_leaves_other_groups_at_defaults() {
        let loaded = load("[highlight]\nkeyword = \"red\"\n");
        for group in Group::ALL {
            if group != Group::Keyword {
                assert_eq!(
                    loaded.theme.style(group),
                    group.style(),
                    "{group:?} stays at its default"
                );
            }
        }
        // The default theme is exactly the old hardcoded one,
        // Comment's italic included.
        let plain = LoadedTheme::built_in();
        assert_eq!(
            plain.theme.style(Group::Comment),
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC)
        );
    }

    #[test]
    fn invalid_colour_falls_back_per_entry_sibling_still_applies() {
        let loaded = load("[highlight]\nkeyword = \"red\"\nstring = \"not-a-colour\"\n");
        assert!(!loaded.invalid);
        assert_eq!(
            loaded.theme.style(Group::Keyword),
            Style::default().fg(Color::Red)
        );
        assert_eq!(loaded.theme.style(Group::String), Group::String.style());
    }

    #[test]
    fn unknown_group_and_wrong_type_entries_are_ignored() {
        let loaded = load("[highlight]\nbogus = \"red\"\ntype = 999\ntag = true\n");
        assert!(!loaded.invalid);
        assert_eq!(loaded.theme, Theme::built_in());
    }

    #[test]
    fn indexed_and_rgb_colours_parse() {
        let loaded = load("[highlight]\nkeyword = 196\nstring = \"#0a1B2c\"\n");
        assert!(!loaded.invalid);
        assert_eq!(
            loaded.theme.style(Group::Keyword),
            Style::default().fg(Color::Indexed(196))
        );
        assert_eq!(
            loaded.theme.style(Group::String),
            Style::default().fg(Color::Rgb(0x0a, 0x1b, 0x2c))
        );
        assert_eq!(loaded.theme.describe(Group::String), "#0a1b2c");
    }

    #[test]
    fn unparseable_file_is_all_defaults_with_invalid_flag() {
        let loaded = load("[highlight\nkeyword = = =\n");
        assert!(loaded.invalid);
        assert_eq!(loaded.theme, Theme::built_in());
    }

    #[test]
    fn missing_file_is_built_in_without_invalid_flag() {
        let dir = std::env::temp_dir().join(format!("rrg-theme-test-{}", std::process::id()));
        let path = dir.join("no-such-theme.toml");
        let loaded = load_from_path(&path);
        assert!(!loaded.invalid);
        assert_eq!(loaded.source, None);
        // The checked path is remembered, so `ThemeSet`
        // can still name it as the Custom source.
        assert_eq!(loaded.checked_path, Some(path));
        assert_eq!(loaded.theme, Theme::built_in());
    }

    #[test]
    fn built_in_theme_describes_all_ten_groups_at_defaults() {
        // The built-in defaults, group by group and chrome
        // field by chrome field (this test carried the
        // removed `--theme` listing's expectations; the
        // values are now asserted on the theme itself).
        let theme = Theme::built_in();
        assert_eq!(theme.describe(Group::Keyword), "magenta");
        assert_eq!(theme.describe(Group::String), "green");
        assert_eq!(theme.describe(Group::Comment), "dark-gray + italic");
        assert_eq!(theme.describe(Group::Function), "blue");
        assert_eq!(theme.describe(Group::Type), "yellow");
        assert_eq!(theme.describe(Group::Constant), "cyan");
        assert_eq!(theme.describe(Group::Property), "light-blue");
        assert_eq!(theme.describe(Group::Variable), "default");
        assert_eq!(theme.describe(Group::Operator), "default");
        assert_eq!(theme.describe(Group::Tag), "red");
        let ui = theme.ui();
        assert_eq!(ui.border, BorderStyle::Rounded);
        assert_eq!(ui.accent, Color::LightBlue);
        assert_eq!(ui.background, None);
        assert_eq!(ui.chrome_background, None);
        assert!(ui.footer_hints);
        assert_eq!(ui.hint_key, Style::default());
        assert_eq!(ui.hint_label, Style::default());
        assert!(ui.hint_labels.is_empty());
    }

    #[test]
    fn table_entry_background_sets_style_bg() {
        let loaded = load(
            "[highlight]\ncomment = { color = \"dark-gray\", background = \"#1a1a2e\", italic = true }\n",
        );
        assert!(!loaded.invalid);
        let expected = Style::default()
            .fg(Color::DarkGray)
            .bg(Color::Rgb(0x1a, 0x1a, 0x2e))
            .add_modifier(Modifier::ITALIC);
        assert_eq!(loaded.theme.style(Group::Comment), expected);
    }

    #[test]
    fn background_describe_format_is_fg_on_bg_then_modifiers() {
        let loaded = load(
            "[highlight]\ncomment = { color = \"dark-gray\", background = \"#1a1a2e\", italic = true }\n",
        );
        assert_eq!(
            loaded.theme.describe(Group::Comment),
            "dark-gray on #1a1a2e + italic"
        );
    }

    #[test]
    fn bad_background_invalidates_whole_entry_sibling_still_applies() {
        // The established pattern: any bad field in a table
        // entry makes the whole entry fall back to its
        // default — background follows it.
        let loaded = load(
            "[highlight]\nkeyword = \"green\"\ncomment = { color = \"dark-gray\", background = \"not-a-colour\", italic = true }\n",
        );
        assert!(!loaded.invalid);
        assert_eq!(
            loaded.theme.style(Group::Keyword),
            Style::default().fg(Color::Green)
        );
        assert_eq!(loaded.theme.style(Group::Comment), Group::Comment.style());
    }

    #[test]
    fn plain_string_entry_has_no_background() {
        let loaded = load("[highlight]\nkeyword = \"green\"\n");
        let style = loaded.theme.style(Group::Keyword);
        assert_eq!(style, Style::default().fg(Color::Green));
        assert_eq!(style.bg, None);
    }

    #[test]
    fn jojo_real_world_shapes_parse() {
        let loaded = load(
            "[highlight]\ncomment = { color = \"dark-gray\", italic = true }\nkeyword = \"green\"\nstring = \"gray\"\n",
        );
        assert!(!loaded.invalid);
        assert_eq!(
            loaded.theme.style(Group::Comment),
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC)
        );
        assert_eq!(loaded.theme.style(Group::Comment).bg, None);
        assert_eq!(
            loaded.theme.style(Group::Keyword),
            Style::default().fg(Color::Green)
        );
        assert_eq!(
            loaded.theme.style(Group::String),
            Style::default().fg(Color::Gray)
        );
    }

    #[test]
    fn ui_defaults_are_the_built_in_theme() {
        let ui = Theme::built_in().ui().clone();
        assert_eq!(ui, UiTheme::default());
        assert_eq!(ui.border, BorderStyle::Rounded);
        assert_eq!(ui.accent, Color::LightBlue);
        assert_eq!(ui.background, None);
        assert_eq!(ui.chrome_background, None);
        assert!(ui.footer_hints);
        assert_eq!(ui.hint_key, Style::default());
        assert_eq!(ui.hint_label, Style::default());
        assert!(ui.hint_labels.is_empty());
        // A file with no [ui] table keeps them too.
        let loaded = load("[highlight]\nkeyword = \"red\"\n");
        assert_eq!(loaded.theme.ui(), &UiTheme::default());
    }

    #[test]
    fn ui_each_field_parses() {
        let loaded = load(
            "[ui]\nborder = \"plain\"\naccent = \"cyan\"\nbackground = \"#101018\"\nchrome_background = 17\nfooter_hints = false\n",
        );
        assert!(!loaded.invalid);
        let ui = loaded.theme.ui();
        assert_eq!(ui.border, BorderStyle::Plain);
        assert_eq!(ui.accent, Color::Cyan);
        assert_eq!(ui.background, Some(Color::Rgb(0x10, 0x10, 0x18)));
        assert_eq!(ui.chrome_background, Some(Color::Indexed(17)));
        assert!(!ui.footer_hints);
        // "none" border and explicit "default" backgrounds.
        let loaded = load("[ui]\nborder = \"none\"\nbackground = \"default\"\n");
        assert_eq!(loaded.theme.ui().border, BorderStyle::None);
        assert_eq!(loaded.theme.ui().background, None);
    }

    #[test]
    fn ui_invalid_values_fall_back_per_entry() {
        let loaded = load(
            "[ui]\nborder = \"wobbly\"\naccent = \"not-a-colour\"\nbackground = true\nfooter_hints = \"yes\"\nchrome_background = \"#202028\"\n",
        );
        assert!(!loaded.invalid);
        let ui = loaded.theme.ui();
        assert_eq!(ui.border, BorderStyle::Rounded);
        assert_eq!(ui.accent, Color::LightBlue);
        assert_eq!(ui.background, None);
        assert!(ui.footer_hints);
        // The one valid sibling still applies.
        assert_eq!(ui.chrome_background, Some(Color::Rgb(0x20, 0x20, 0x28)));
    }

    #[test]
    fn ui_non_table_falls_back_to_ui_defaults_only() {
        // [highlight] overrides still apply and the file is
        // not flagged invalid: only the UI settings default.
        let loaded = load("ui = \"rounded\"\n[highlight]\nkeyword = \"red\"\n");
        assert!(!loaded.invalid);
        assert_eq!(
            loaded.theme.style(Group::Keyword),
            Style::default().fg(Color::Red)
        );
        assert_eq!(loaded.theme.ui(), &UiTheme::default());
    }

    #[test]
    fn ui_hint_styles_parse_with_the_highlight_grammar() {
        // Table form for the key segment, bare colour for
        // the label segment — the same two forms a
        // [highlight] entry takes.
        let loaded = load(
            "[ui]\nhint_key = { color = \"white\", bold = true }\nhint_label = \"dark-gray\"\n",
        );
        assert!(!loaded.invalid);
        let ui = loaded.theme.ui();
        assert_eq!(
            ui.hint_key,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD)
        );
        assert_eq!(ui.hint_label, Style::default().fg(Color::DarkGray));
        // A malformed segment style keeps the no-override
        // default while its valid sibling still applies.
        let loaded = load("[ui]\nhint_key = \"not-a-colour\"\nhint_label = \"red\"\n");
        assert!(!loaded.invalid);
        assert_eq!(loaded.theme.ui().hint_key, Style::default());
        assert_eq!(
            loaded.theme.ui().hint_label,
            Style::default().fg(Color::Red)
        );
    }

    #[test]
    fn ui_hint_labels_rename_hide_and_ignore_unknowns() {
        let loaded = load(
            "[ui.hint_labels]\nquit = \"exit\"\nfold = \"\"\nbogus = \"nope\"\nsave = 3\n",
        );
        assert!(!loaded.invalid);
        let ui = loaded.theme.ui();
        assert_eq!(ui.hint_label_text("quit"), Some("exit"));
        // An empty label is a real override: hide it.
        assert_eq!(ui.hint_label_text("fold"), Some(""));
        // Unknown ids and non-string labels never land.
        assert_eq!(ui.hint_label_text("bogus"), None);
        assert_eq!(ui.hint_label_text("save"), None);
        assert_eq!(ui.hint_label_text("edit"), None);
        // A non-table hint_labels falls back to no overrides.
        let loaded = load("[ui]\nhint_labels = \"quit\"\n");
        assert!(!loaded.invalid);
        assert!(loaded.theme.ui().hint_labels.is_empty());
    }

    #[test]
    fn ui_unknown_keys_are_ignored() {
        let loaded = load("[ui]\nbogus = \"plain\"\nborder = \"plain\"\n");
        assert!(!loaded.invalid);
        assert_eq!(loaded.theme.ui().border, BorderStyle::Plain);
        assert_eq!(loaded.theme.ui().accent, Color::LightBlue);
    }

    #[test]
    fn reversed_over_backgrounded_span_keeps_its_background() {
        // The composition `row_line` uses: the group's
        // style, REVERSED added over it. The background (and
        // foreground) survive — REVERSED is a modifier, not
        // a replacement style.
        let loaded =
            load("[highlight]\ncomment = { color = \"dark-gray\", background = \"#1a1a2e\" }\n");
        let style = loaded
            .theme
            .style(Group::Comment)
            .add_modifier(Modifier::REVERSED);
        assert_eq!(style.bg, Some(Color::Rgb(0x1a, 0x1a, 0x2e)));
        assert_eq!(style.fg, Some(Color::DarkGray));
        assert!(style.add_modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn invalid_file_loads_as_flagged_defaults() {
        let loaded = load("not [valid toml");
        assert!(loaded.invalid);
        assert_eq!(loaded.source, Some(PathBuf::from("/tmp/theme.toml")));
        // And the theme itself is entirely the defaults.
        assert_eq!(loaded.theme, Theme::built_in());
    }

    /// An environment lookup backed by a fixed set of
    /// variables, so the resolver tests never touch the
    /// real environment.
    fn fake_env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: std::collections::HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |name| map.get(name).map(|v| OsString::from(v.as_str()))
    }

    #[test]
    fn home_prefers_home_when_set() {
        let env = fake_env(&[("HOME", "/home/jo"), ("USERPROFILE", "C:\\Users\\ncode")]);
        assert_eq!(home_dir_with(&env), Some(PathBuf::from("/home/jo")));
        assert_eq!(
            theme_path_with(&env),
            Some(PathBuf::from("/home/jo/.config/gev/theme.toml"))
        );
    }

    #[test]
    fn home_falls_back_to_userprofile_when_home_unset_or_empty() {
        let unset = fake_env(&[("USERPROFILE", "C:\\Users\\ncode")]);
        assert_eq!(
            home_dir_with(&unset),
            Some(PathBuf::from("C:\\Users\\ncode"))
        );
        let empty = fake_env(&[("HOME", ""), ("USERPROFILE", "C:\\Users\\ncode")]);
        assert_eq!(
            home_dir_with(&empty),
            Some(PathBuf::from("C:\\Users\\ncode"))
        );
        assert_eq!(
            theme_path_with(&unset),
            Some(PathBuf::from("C:\\Users\\ncode/.config/gev/theme.toml"))
        );
    }

    #[test]
    fn home_combines_homedrive_and_homepath_as_last_resort() {
        let env = fake_env(&[("HOMEDRIVE", "C:"), ("HOMEPATH", "\\Users\\ncode")]);
        assert_eq!(home_dir_with(&env), Some(PathBuf::from("C:\\Users\\ncode")));
        // USERPROFILE still outranks the pair.
        let env = fake_env(&[
            ("USERPROFILE", "D:\\Users\\ncode"),
            ("HOMEDRIVE", "C:"),
            ("HOMEPATH", "\\Users\\ncode"),
        ]);
        assert_eq!(home_dir_with(&env), Some(PathBuf::from("D:\\Users\\ncode")));
    }

    #[test]
    fn home_is_none_when_nothing_resolves() {
        let env = fake_env(&[]);
        assert_eq!(home_dir_with(&env), None);
        assert_eq!(theme_path_with(&env), None);
        // Half of the HOMEDRIVE/HOMEPATH pair is not enough.
        let env = fake_env(&[("HOMEDRIVE", "C:")]);
        assert_eq!(home_dir_with(&env), None);
    }

    #[test]
    fn state_path_resolves_beside_the_theme_file() {
        // Same home resolution as the theme file, same
        // directory — only the file name differs.
        let env = fake_env(&[("HOME", "/home/jo")]);
        assert_eq!(
            state_path_with(&env),
            Some(PathBuf::from("/home/jo/.config/gev/state.toml"))
        );
        let env = fake_env(&[("USERPROFILE", "C:\\Users\\ncode")]);
        assert_eq!(
            state_path_with(&env),
            Some(PathBuf::from("C:\\Users\\ncode/.config/gev/state.toml"))
        );
        let env = fake_env(&[]);
        assert_eq!(state_path_with(&env), None);
    }

    #[test]
    fn config_file_path_resolves_ai_toml_beside_theme_and_state() {
        // A2 characterization: the AI config's path is
        // the same home chain and the same directory as
        // theme.toml / state.toml — only the file name
        // differs. This composition is what
        // `crate::ai::ai_path` resolves, pinned here on
        // every branch of the chain, Windows shapes
        // included (through the fake environment — the
        // chain logic, not a live Windows machine).
        let env = fake_env(&[("HOME", "/home/jo")]);
        assert_eq!(
            config_file_path_with(&env, "ai.toml"),
            Some(PathBuf::from("/home/jo/.config/gev/ai.toml"))
        );
        // Windows branch: no HOME, USERPROFILE set.
        let env = fake_env(&[("USERPROFILE", "C:\\Users\\ncode")]);
        assert_eq!(
            config_file_path_with(&env, "ai.toml"),
            Some(PathBuf::from("C:\\Users\\ncode/.config/gev/ai.toml"))
        );
        // Windows last resort: HOMEDRIVE + HOMEPATH.
        let env = fake_env(&[("HOMEDRIVE", "C:"), ("HOMEPATH", "\\Users\\ncode")]);
        assert_eq!(
            config_file_path_with(&env, "ai.toml"),
            Some(PathBuf::from("C:\\Users\\ncode/.config/gev/ai.toml"))
        );
        // An empty HOME falls through to USERPROFILE.
        let env = fake_env(&[("HOME", ""), ("USERPROFILE", "C:\\Users\\ncode")]);
        assert_eq!(
            config_file_path_with(&env, "ai.toml"),
            Some(PathBuf::from("C:\\Users\\ncode/.config/gev/ai.toml"))
        );
        // Nothing resolves: no path (the AI config then
        // loads as the built-in defaults).
        let env = fake_env(&[]);
        assert_eq!(config_file_path_with(&env, "ai.toml"), None);
    }

    #[test]
    fn engine_paths_agree_with_the_theme_wrappers_across_the_matrix() {
        // A6c-3 consolidation pin: the chain lives
        // engine-side now (`ai_engine::paths`) and
        // the theme wrappers above delegate to it.
        // The A2 pins pin the values; this pins
        // that the two surfaces cannot drift apart,
        // across the same fake-environment matrix —
        // including the future gevcard.toml, which
        // will resolve through the same chain.
        let matrix: Vec<Vec<(&str, &str)>> = vec![
            vec![("HOME", "/home/jo")],
            vec![("HOME", "/home/jo"), ("USERPROFILE", "C:\\Users\\ncode")],
            vec![("USERPROFILE", "C:\\Users\\ncode")],
            vec![("HOME", ""), ("USERPROFILE", "C:\\Users\\ncode")],
            vec![("HOMEDRIVE", "C:"), ("HOMEPATH", "\\Users\\ncode")],
            vec![("HOMEDRIVE", "C:")],
            vec![],
        ];
        for pairs in &matrix {
            let env = fake_env(pairs);
            assert_eq!(
                home_dir_with(&env),
                crate::ai_engine::paths::home_dir_with(&env)
            );
            assert_eq!(
                theme_path_with(&env),
                crate::ai_engine::paths::theme_path_with(&env)
            );
            assert_eq!(
                state_path_with(&env),
                crate::ai_engine::paths::state_path_with(&env)
            );
            for name in ["ai.toml", "gevcard.toml"] {
                assert_eq!(
                    config_file_path_with(&env, name),
                    crate::ai_engine::paths::config_file_path_with(&env, name)
                );
            }
        }
    }

    #[test]
    fn preset_from_name_round_trips_every_preset() {
        for preset in PresetId::ORDER {
            assert_eq!(PresetId::from_name(preset.name()), Some(preset));
        }
        assert_eq!(PresetId::from_name("Nope"), None);
        assert_eq!(PresetId::from_name("matrix"), None);
        assert_eq!(PresetId::from_name(""), None);
    }

    #[test]
    fn try_set_active_respects_custom_availability() {
        // No theme file: Custom is not in the cycle, so a
        // stored Custom cannot apply — the startup
        // selection (Default) stands. Built-ins apply.
        let mut set = ThemeSet::from_loaded(&LoadedTheme::built_in());
        assert!(!set.custom_available());
        assert!(!set.try_set_active(PresetId::Custom));
        assert_eq!(set.active(), PresetId::Default);
        assert!(set.try_set_active(PresetId::Matrix));
        assert_eq!(set.active(), PresetId::Matrix);
        // With a file, Custom applies like any preset.
        let loaded = load_from_str(
            "[highlight]\nkeyword = \"green\"\n",
            Some(PathBuf::from("/tmp/theme.toml")),
        );
        let mut set = ThemeSet::from_loaded(&loaded);
        assert!(set.custom_available());
        assert!(set.try_set_active(PresetId::Default));
        assert!(set.try_set_active(PresetId::Custom));
        assert_eq!(set.active(), PresetId::Custom);
    }

    #[test]
    fn checked_path_is_recorded_when_no_file_was_there() {
        let dir = std::env::temp_dir().join(format!("rrg-theme-test-{}", std::process::id()));
        let path = dir.join("no-such-theme.toml");
        let loaded = load_from_path(&path);
        assert_eq!(loaded.source, None);
        assert_eq!(loaded.checked_path, Some(path));
        assert_eq!(loaded.theme, Theme::built_in());
    }

    /// A temp home directory holding a theme.toml that sets
    /// keyword to green; returns (home, theme file).
    fn write_theme_home(tag: &str) -> (PathBuf, PathBuf) {
        let home =
            std::env::temp_dir().join(format!("gev-theme-home-{}-{tag}", std::process::id()));
        let gev_dir = home.join(".config").join("gev");
        std::fs::create_dir_all(&gev_dir).unwrap();
        let theme_file = gev_dir.join("theme.toml");
        std::fs::write(&theme_file, "[highlight]\nkeyword = \"green\"\n").unwrap();
        (home, theme_file)
    }

    #[test]
    fn load_with_finds_theme_toml_under_a_temp_home() {
        let (home, theme_file) = write_theme_home("home");
        let env = fake_env(&[("HOME", home.to_str().unwrap())]);
        let loaded = load_with(&env);
        assert!(!loaded.invalid);
        assert_eq!(loaded.source, Some(theme_file.clone()));
        assert_eq!(loaded.theme.describe(Group::Keyword), "green");
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn load_with_finds_theme_toml_via_userprofile_when_home_is_unset() {
        // Jojo's Windows case: HOME is not an environment
        // variable there, so the file under %USERPROFILE%
        // must be found through the fallback.
        let (home, theme_file) = write_theme_home("userprofile");
        let env = fake_env(&[("USERPROFILE", home.to_str().unwrap())]);
        let loaded = load_with(&env);
        assert!(!loaded.invalid);
        assert_eq!(loaded.source, Some(theme_file.clone()));
        assert_eq!(loaded.theme.describe(Group::Keyword), "green");
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn default_preset_is_exactly_the_built_in_theme() {
        assert_eq!(
            PresetId::Default.builtin_theme(),
            Some(Theme::built_in())
        );
        assert_eq!(PresetId::Custom.builtin_theme(), None);
    }

    #[test]
    fn bare_preset_is_the_pre_chrome_look() {
        let bare = PresetId::Bare.builtin_theme().unwrap();
        // Default syntax colours, group for group.
        for group in Group::ALL {
            assert_eq!(bare.style(group), group.style(), "{group:?}");
        }
        assert_eq!(bare.ui().border, BorderStyle::None);
        assert!(!bare.ui().footer_hints);
        assert_eq!(bare.ui().background, None);
        assert_eq!(bare.ui().chrome_background, None);
    }

    #[test]
    fn midnight_preset_exercises_the_backgrounds() {
        let midnight = PresetId::Midnight.builtin_theme().unwrap();
        let ui = midnight.ui();
        assert_eq!(ui.border, BorderStyle::Rounded);
        assert_eq!(ui.background, Some(Color::Rgb(0x0f, 0x11, 0x1a)));
        assert_eq!(ui.chrome_background, Some(Color::Rgb(0x17, 0x1a, 0x2b)));
        assert_eq!(ui.accent, Color::Rgb(0x7a, 0xa2, 0xf7));
        assert!(ui.footer_hints);
        // Syntax colours lightened for the ink: the
        // comment is gray (not the default's dark-gray),
        // still italic; function takes the accent.
        assert_eq!(
            midnight.style(Group::Comment),
            Style::default()
                .fg(Color::Gray)
                .add_modifier(Modifier::ITALIC)
        );
        assert_eq!(
            midnight.style(Group::Function),
            Style::default().fg(Color::Rgb(0x7a, 0xa2, 0xf7))
        );
        assert_eq!(
            midnight.style(Group::Keyword),
            Style::default().fg(Color::LightMagenta)
        );
    }

    #[test]
    fn matrix_preset_is_jojos_theme_exactly() {
        // The values are Jojo's own theme file, promoted
        // to a built-in; they are pinned so the preset
        // cannot drift from what he specified.
        assert_eq!(
            PresetId::ORDER,
            [
                PresetId::Default,
                PresetId::Midnight,
                PresetId::Contrast,
                PresetId::Bare,
                PresetId::Matrix,
                PresetId::Custom
            ]
        );
        assert_eq!(PresetId::Matrix.name(), "Matrix");
        let matrix = PresetId::Matrix.builtin_theme().unwrap();
        let bold = |c: Color| {
            Style::default()
                .fg(c)
                .add_modifier(Modifier::BOLD)
        };
        assert_eq!(matrix.style(Group::Keyword), bold(Color::White));
        assert_eq!(
            matrix.style(Group::String),
            Style::default().fg(Color::Gray)
        );
        assert_eq!(
            matrix.style(Group::Comment),
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC)
        );
        assert_eq!(matrix.style(Group::Function), bold(Color::Green));
        assert_eq!(
            matrix.style(Group::Type),
            Style::default().fg(Color::LightGreen)
        );
        assert_eq!(matrix.style(Group::Constant), bold(Color::Yellow));
        assert_eq!(
            matrix.style(Group::Property),
            Style::default().fg(Color::LightBlue)
        );
        assert_eq!(matrix.style(Group::Variable), bold(Color::White));
        assert_eq!(matrix.style(Group::Operator), Style::default());
        assert_eq!(
            matrix.style(Group::Tag),
            Style::default().fg(Color::Red)
        );
        let ui = matrix.ui();
        assert_eq!(ui.border, BorderStyle::None);
        assert_eq!(ui.accent, Color::Green);
        assert_eq!(ui.background, None);
        assert_eq!(ui.chrome_background, None);
        assert!(ui.footer_hints);
    }

    #[test]
    fn contrast_preset_bolds_keywords_and_stays_tint_free() {
        let contrast = PresetId::Contrast.builtin_theme().unwrap();
        let keyword = contrast.style(Group::Keyword);
        assert_eq!(keyword.fg, Some(Color::LightMagenta));
        assert!(keyword.add_modifier.contains(Modifier::BOLD));
        assert_eq!(contrast.ui().accent, Color::Yellow);
        assert_eq!(contrast.ui().border, BorderStyle::Rounded);
        assert_eq!(contrast.ui().background, None);
        assert_eq!(contrast.ui().chrome_background, None);
        assert_eq!(
            contrast.style(Group::Variable),
            Style::default().fg(Color::White)
        );
    }

    #[test]
    fn theme_set_without_a_file_starts_on_default_and_skips_custom() {
        let mut set = ThemeSet::from_loaded(&LoadedTheme::built_in());
        assert_eq!(set.active(), PresetId::Default);
        assert!(!set.custom_available());
        assert!(!set.active_invalid());
        assert_eq!(set.active_theme(), Theme::built_in());
        // The full cycle, Custom skipped throughout.
        let landed: Vec<PresetId> = (0..5).map(|_| set.cycle_next()).collect();
        assert_eq!(
            landed,
            vec![
                PresetId::Midnight,
                PresetId::Contrast,
                PresetId::Bare,
                PresetId::Matrix,
                PresetId::Default
            ]
        );
    }

    #[test]
    fn theme_set_with_a_file_starts_on_custom_and_cycles_through_it() {
        let loaded = load("[highlight]\nkeyword = \"green\"\n");
        let mut set = ThemeSet::from_loaded(&loaded);
        assert_eq!(set.active(), PresetId::Custom);
        assert!(set.custom_available());
        assert!(!set.active_invalid());
        assert_eq!(set.active_theme(), loaded.theme);
        assert_eq!(
            set.custom_path(),
            Some(Path::new("/tmp/theme.toml"))
        );
        // Custom is last in the order: from Custom the
        // cycle wraps to Default, and Matrix leads back
        // into Custom.
        assert_eq!(set.cycle_next(), PresetId::Default);
        assert_eq!(set.cycle_next(), PresetId::Midnight);
        assert_eq!(set.cycle_next(), PresetId::Contrast);
        assert_eq!(set.cycle_next(), PresetId::Bare);
        assert_eq!(set.cycle_next(), PresetId::Matrix);
        assert_eq!(set.cycle_next(), PresetId::Custom);
        assert_eq!(set.active_theme(), loaded.theme);
    }

    #[test]
    fn theme_set_with_an_invalid_file_starts_on_custom_badged() {
        let loaded = load("not [valid toml");
        let set = ThemeSet::from_loaded(&loaded);
        assert_eq!(set.active(), PresetId::Custom);
        assert!(set.active_invalid());
        assert_eq!(set.active_theme(), Theme::built_in());
        // Cycling away to a built-in clears the badge
        // condition: only an active Custom can be invalid.
        let mut set = set;
        assert_eq!(set.cycle_next(), PresetId::Default);
        assert!(!set.active_invalid());
    }

    #[test]
    fn theme_set_starting_active_and_custom_source() {
        // No file: Default active, Custom unavailable.
        let set = ThemeSet::from_loaded(&LoadedTheme::built_in());
        assert_eq!(set.active(), PresetId::Default);
        assert!(!set.custom_available());
        assert_eq!(set.custom_path(), None);
        // A file: Custom active, named by its path.
        let set = ThemeSet::from_loaded(&load("[highlight]\nkeyword = \"green\"\n"));
        assert_eq!(set.active(), PresetId::Custom);
        assert!(set.custom_available());
        assert_eq!(
            set.custom_path(),
            Some(std::path::Path::new("/tmp/theme.toml"))
        );
        assert!(!set.active_invalid());
        // An invalid file: Custom still active, flagged.
        let set = ThemeSet::from_loaded(&load("not [valid toml"));
        assert_eq!(set.active(), PresetId::Custom);
        assert!(set.active_invalid());
    }

    #[test]
    fn custom_reload_keeps_last_good_on_invalid_and_survives_deletion() {
        let good = load("[highlight]\nkeyword = \"green\"\n");
        let mut set = ThemeSet::from_loaded(&good);
        // A valid reload replaces the theme.
        let better = load("[highlight]\nkeyword = \"red\"\nstring = \"gray\"\n");
        assert!(set.note_custom_reloaded(&better));
        assert_eq!(set.active_theme(), better.theme);
        // An invalid reload keeps the last good theme and
        // only raises the flag.
        let broken = load("not [valid toml");
        assert!(set.note_custom_reloaded(&broken));
        assert_eq!(set.active_theme(), better.theme);
        assert!(set.active_invalid());
        // The same invalid reload again changes nothing.
        assert!(!set.note_custom_reloaded(&broken));
        // Deletion keeps the look, clears the flag, and
        // Custom stays in the cycle.
        assert!(set.note_custom_deleted());
        assert!(!set.active_invalid());
        assert_eq!(set.active_theme(), better.theme);
        assert!(set.custom_available());
        assert!(!set.note_custom_deleted(), "a second deletion is a no-op");
    }

    #[test]
    fn custom_appearing_after_startup_joins_the_cycle() {
        let mut set = ThemeSet::from_loaded(&LoadedTheme::built_in());
        assert!(!set.custom_available());
        let appeared = load("[highlight]\nkeyword = \"green\"\n");
        assert!(set.note_custom_reloaded(&appeared));
        assert!(set.custom_available());
        // Still on Default — the appearance is silent —
        // but the cycle now reaches Custom.
        assert_eq!(set.active(), PresetId::Default);
        let landed: Vec<PresetId> = (0..6).map(|_| set.cycle_next()).collect();
        assert_eq!(
            landed,
            vec![
                PresetId::Midnight,
                PresetId::Contrast,
                PresetId::Bare,
                PresetId::Matrix,
                PresetId::Custom,
                PresetId::Default
            ]
        );
        assert_eq!(set.active_theme(), Theme::built_in());
    }

    #[test]
    fn ui_search_styles_default_parse_and_fall_back() {
        // The built-in defaults: black on yellow for a
        // match, black on orange for the current one.
        let ui = UiTheme::default();
        assert_eq!(
            ui.search_match,
            Style::default().fg(Color::Black).bg(Color::Yellow)
        );
        assert_eq!(
            ui.search_current,
            Style::default()
                .fg(Color::Black)
                .bg(Color::Rgb(0xff, 0xa5, 0x00))
        );
        // Both entry forms parse (a bare colour, a table);
        // a malformed sibling keeps its default.
        let loaded = load(
            "[ui]\nsearch_match = \"red\"\nsearch_current = { color = \"white\", background = \"blue\", bold = true }\n",
        );
        let ui = loaded.theme.ui();
        assert_eq!(ui.search_match, Style::default().fg(Color::Red));
        assert_eq!(
            ui.search_current,
            Style::default()
                .fg(Color::White)
                .bg(Color::Blue)
                .add_modifier(Modifier::BOLD)
        );
        let loaded = load("[ui]\nsearch_match = \"not-a-colour\"\n");
        assert_eq!(
            loaded.theme.ui().search_match,
            Style::default().fg(Color::Black).bg(Color::Yellow)
        );
        // `find` is a renameable hint id now.
        let loaded = load("[ui.hint_labels]\nfind = \"search\"\n");
        assert_eq!(loaded.theme.ui().hint_label_text("find"), Some("search"));
    }

    #[test]
    fn thinking_style_default_is_a_readable_mid_gray() {
        // The shipped default: #9a9a9a + italic — NOT
        // the dark-gray + DIM painting that proved too
        // dark to read (Jojo's hands-on report).
        let ui = UiTheme::default();
        assert_eq!(
            ui.thinking,
            Style::default()
                .fg(Color::Rgb(0x9a, 0x9a, 0x9a))
                .add_modifier(Modifier::ITALIC)
        );
        assert!(!ui.thinking.add_modifier.contains(Modifier::DIM));
        // The entry parses like the find styles (both
        // forms; a malformed one keeps the default).
        let loaded = load("[ui]\nthinking = \"gray\"\n");
        assert_eq!(
            loaded.theme.ui().thinking,
            Style::default().fg(Color::Gray)
        );
        let loaded = load("[ui]\nthinking = \"not-a-colour\"\n");
        assert_eq!(loaded.theme.ui().thinking, UiTheme::default().thinking);
    }

    #[test]
    fn template_parses_to_exactly_the_built_in_defaults() {
        let loaded = load_from_str(TEMPLATE, Some(PathBuf::from("/tmp/theme.toml")));
        assert!(!loaded.invalid);
        assert_eq!(loaded.theme, Theme::built_in());
        // The template ends with its documentation: every
        // line after the last TOML line is a comment, and
        // the block covers the format's moving parts.
        let lines: Vec<&str> = TEMPLATE.lines().collect();
        let tail_start = lines
            .iter()
            .rposition(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .expect("the template has TOML content");
        let tail = &lines[tail_start + 1..];
        assert!(
            tail.iter().all(|l| l.is_empty() || l.starts_with('#')),
            "everything after the TOML is comment: {tail:?}"
        );
        for needle in [
            "hint_key",
            "hint_labels",
            "\"rounded\"",
            "#rrggbb",
            "Matrix",
            "footer_hints",
        ] {
            assert!(TEMPLATE.contains(needle), "the docs mention {needle}");
        }
    }

    #[test]
    fn fresh_home_creates_the_template_and_starts_on_default() {
        let home =
            std::env::temp_dir().join(format!("gev-theme-fresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let env = fake_env(&[("HOME", home.to_str().unwrap())]);
        let loaded = load_with(&env);
        // The file (and its directory) now exist, holding
        // exactly the template.
        let theme_file = home.join(".config").join("gev").join("theme.toml");
        assert_eq!(
            std::fs::read_to_string(&theme_file).expect("the template was written"),
            TEMPLATE
        );
        // But the run itself is the no-file outcome: the
        // template was not there when the user arrived, so
        // it must not be mislabelled Custom.
        assert!(!loaded.invalid);
        assert_eq!(loaded.source, None);
        assert_eq!(loaded.checked_path, Some(theme_file));
        assert_eq!(loaded.theme, Theme::built_in());
        let set = ThemeSet::from_loaded(&loaded);
        assert_eq!(set.active(), PresetId::Default);
        assert!(!set.custom_available());
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn preexisting_file_is_never_overwritten_and_starts_custom() {
        let (home, theme_file) = write_theme_home("preexisting");
        let before = std::fs::read_to_string(&theme_file).unwrap();
        let env = fake_env(&[("HOME", home.to_str().unwrap())]);
        let loaded = load_with(&env);
        // Untouched on disk, loaded as the user's theme.
        assert_eq!(std::fs::read_to_string(&theme_file).unwrap(), before);
        assert_eq!(loaded.source, Some(theme_file));
        assert_eq!(
            loaded.theme.style(Group::Keyword),
            Style::default().fg(Color::Green)
        );
        let set = ThemeSet::from_loaded(&loaded);
        assert_eq!(set.active(), PresetId::Custom);
        assert!(set.custom_available());
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn uncreatable_theme_location_still_yields_defaults() {
        // HOME points at a regular file: the .config/gev
        // directory can never be created under it. Creation
        // is best-effort — the load must not panic or flag
        // the theme invalid, just proceed on the defaults.
        let file_home =
            std::env::temp_dir().join(format!("gev-theme-filehome-{}", std::process::id()));
        std::fs::write(&file_home, "not a directory").unwrap();
        let env = fake_env(&[("HOME", file_home.to_str().unwrap())]);
        let loaded = load_with(&env);
        assert!(!loaded.invalid);
        assert_eq!(loaded.source, None);
        assert_eq!(loaded.theme, Theme::built_in());
        std::fs::remove_file(&file_home).ok();
    }
}

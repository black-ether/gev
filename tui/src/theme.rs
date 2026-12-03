//! The user-editable highlight theme for `rrg-view`.
//!
//! At startup the viewer looks for `theme.toml` next to the
//! user profile directory — the sibling of the directory
//! `rrg::tier2::user_profile_dir()` returns, i.e.
//! `$HOME/.config/rrg/theme.toml` (the same `$HOME`-based
//! layout on every platform, Windows included; `rrg` does
//! not use `%APPDATA%`). When the file is absent the built-in
//! defaults — exactly `Group::style()` — apply and nothing
//! is said about it. When it is present, its `[highlight]`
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
//! `color` / `italic` / `bold` fields. An entry fully
//! specifies its group's style: a plain colour entry carries
//! no modifiers, and a table entry's missing flags are
//! `false`.
//!
//! Fallback is per entry and never panics: an unknown group
//! name is ignored, and an entry with an unknown colour or a
//! wrong-typed value keeps its default while its valid
//! siblings still apply. Only a file that does not parse as
//! TOML at all (or whose `[highlight]` is not a table) falls
//! back wholesale — and that case is flagged, so the viewer
//! can badge it in the header line and `--theme` can say so.

use std::path::{Path, PathBuf};

use ratatui::style::{Color, Modifier, Style};
use serde::Deserialize;

use crate::highlight::Group;

/// A resolved highlight theme: one `Style` per `Group`,
/// indexed by `Group::index`.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    styles: [Style; 10],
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
        Theme { styles }
    }

    /// The resolved style of one group.
    pub fn style(&self, group: Group) -> Style {
        self.styles[group.index()]
    }

    /// A one-line description of one group's style, in the
    /// `--theme` listing's vocabulary: `magenta`,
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
}

impl LoadedTheme {
    /// The no-file outcome: built-in defaults, no source.
    pub fn built_in() -> LoadedTheme {
        LoadedTheme {
            theme: Theme::built_in(),
            source: None,
            invalid: false,
        }
    }
}

/// The theme file's path: the parent of the user profile
/// directory (`$HOME/.config/rrg/profiles`), plus
/// `theme.toml` — i.e. `$HOME/.config/rrg/theme.toml`.
/// `None` when `HOME` is unset (then there is nowhere to
/// look, and the defaults apply).
pub fn theme_path() -> Option<PathBuf> {
    rrg::tier2::user_profile_dir()?
        .parent()
        .map(|dir| dir.join("theme.toml"))
}

/// Load the theme from its default location. A missing
/// file is the ordinary no-theme case, not an error.
pub fn load() -> LoadedTheme {
    match theme_path() {
        Some(path) => load_from_path(&path),
        None => LoadedTheme::built_in(),
    }
}

/// Load the theme from an explicit path (the injectable
/// core the tests use, so no test ever touches the real
/// `$HOME`). A nonexistent path is the no-file case.
pub fn load_from_path(path: &Path) -> LoadedTheme {
    match std::fs::read_to_string(path) {
        Ok(text) => load_from_str(&text, Some(path.to_path_buf())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => LoadedTheme::built_in(),
        // The file is there but unreadable: surface it like
        // an unparseable file rather than failing silently.
        Err(_) => LoadedTheme {
            theme: Theme::built_in(),
            source: Some(path.to_path_buf()),
            invalid: true,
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
    };
    let raw: RawFile = match toml::from_str(text) {
        Ok(raw) => raw,
        Err(_) => return invalid(),
    };
    let mut loaded = LoadedTheme {
        theme: Theme::built_in(),
        source,
        invalid: false,
    };
    let Some(highlight) = raw.highlight else {
        // A parseable file with no [highlight] table simply
        // overrides nothing.
        return loaded;
    };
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
    loaded
}

/// The `--theme` listing: a source line, then one line per
/// group in `Group::ALL` order.
pub fn format_listing(loaded: &LoadedTheme) -> String {
    let mut out = String::new();
    match (&loaded.source, loaded.invalid) {
        (None, _) => out.push_str("theme: built-in defaults\n"),
        (Some(path), false) => {
            out.push_str(&format!("theme: {}\n", path.display()));
        }
        (Some(path), true) => {
            out.push_str(&format!(
                "theme: {} (invalid, using defaults)\n",
                path.display()
            ));
        }
    }
    for group in Group::ALL {
        out.push_str(&format!(
            "{} = {}\n",
            group.name(),
            loaded.theme.describe(group)
        ));
    }
    out
}

/// The raw file shape: only `[highlight]` is read, and it is
/// kept as a generic value so one bad entry cannot fail the
/// whole file's deserialization.
#[derive(Deserialize)]
struct RawFile {
    highlight: Option<toml::Value>,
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
        // A bare colour: that colour, no modifiers.
        toml::Value::String(_) | toml::Value::Integer(_) => {
            let colour = parse_colour(value)?;
            Some(style_of(colour, false, false))
        }
        toml::Value::Table(table) => {
            let colour = match table.get("color") {
                Some(v) => parse_colour(v)?,
                None => Colour::Default,
            };
            let flag = |key: &str| -> Option<bool> {
                match table.get(key) {
                    Some(toml::Value::Boolean(b)) => Some(*b),
                    None => Some(false),
                    Some(_) => None,
                }
            };
            Some(style_of(colour, flag("italic")?, flag("bold")?))
        }
        _ => None,
    }
}

fn style_of(colour: Colour, italic: bool, bold: bool) -> Style {
    let mut style = Style::default();
    if let Colour::Set(c) = colour {
        style = style.fg(c);
    }
    if italic {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    style
}

/// Describe a style in the `--theme` vocabulary.
fn describe_style(style: Style) -> String {
    let mut out = match style.fg {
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
    };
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
        let loaded = load_from_path(&dir.join("no-such-theme.toml"));
        assert!(!loaded.invalid);
        assert_eq!(loaded.source, None);
        assert_eq!(loaded.theme, Theme::built_in());
    }

    #[test]
    fn listing_with_no_file_lists_all_ten_groups_at_defaults() {
        let listing = format_listing(&LoadedTheme::built_in());
        let lines: Vec<&str> = listing.lines().collect();
        assert_eq!(lines.len(), 11);
        assert_eq!(lines[0], "theme: built-in defaults");
        assert_eq!(lines[1], "keyword = magenta");
        assert_eq!(lines[2], "string = green");
        assert_eq!(lines[3], "comment = dark-gray + italic");
        assert_eq!(lines[4], "function = blue");
        assert_eq!(lines[5], "type = yellow");
        assert_eq!(lines[6], "constant = cyan");
        assert_eq!(lines[7], "property = light-blue");
        assert_eq!(lines[8], "variable = default");
        assert_eq!(lines[9], "operator = default");
        assert_eq!(lines[10], "tag = red");
    }

    #[test]
    fn listing_notes_an_invalid_file() {
        let loaded = load("not [valid toml");
        let listing = format_listing(&loaded);
        assert!(listing.starts_with("theme: /tmp/theme.toml (invalid, using defaults)\n"));
        // And the groups listed are the defaults.
        assert!(listing.contains("keyword = magenta\n"));
    }
}

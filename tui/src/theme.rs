//! The user-editable highlight theme for `rrg-view`.
//!
//! At startup the viewer looks for `theme.toml` in the
//! `rrg` config directory: `<home>/.config/rrg/theme.toml`.
//! The home directory is the first of these variables that
//! is set and non-empty: `HOME`, then `%USERPROFILE%`,
//! then `%HOMEDRIVE%` + `%HOMEPATH%`. `HOME` is the usual
//! Unix case; the other two are the variables Windows
//! actually sets — Windows does not define `HOME` as an
//! environment variable (the `$HOME` PowerShell shows is
//! a shell variable, not an exported one), so a `HOME`-only
//! lookup silently finds no home there. `%APPDATA%` is not
//! used. When no home directory resolves, or the file is
//! absent, the built-in defaults — exactly `Group::style()`
//! — apply; the viewer itself says nothing about that, but
//! `rrg-view --theme` reports which path it checked (or
//! that no home directory could be resolved). When the file
//! is present, its `[highlight]` table overrides the
//! defaults entry by entry:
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

use std::ffi::OsString;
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
    /// When no file was loaded (`source` is `None`): the
    /// path that was checked and held no theme file, so the
    /// `--theme` listing can say where it looked. `None`
    /// here means no home directory could be resolved at
    /// all, so there was nowhere to look. Meaningless when
    /// `source` is `Some`.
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

/// The user's home directory, resolved from an environment
/// lookup (a parameter, so the tests can drive the whole
/// chain without touching the real environment). The first
/// variable that is set and non-empty wins: `HOME`, then
/// `USERPROFILE`, then `HOMEDRIVE` + `HOMEPATH` combined.
/// The fallbacks exist for Windows, which does not define
/// `HOME` as an environment variable; on Unix the extra
/// variables are simply never set, so the chain still ends
/// at `HOME` there.
fn home_dir_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let var = |name: &str| get(name).filter(|v| !v.is_empty());
    if let Some(home) = var("HOME") {
        return Some(PathBuf::from(home));
    }
    if let Some(profile) = var("USERPROFILE") {
        return Some(PathBuf::from(profile));
    }
    if let (Some(drive), Some(path)) = (var("HOMEDRIVE"), var("HOMEPATH")) {
        let mut joined = drive;
        joined.push(&path);
        return Some(PathBuf::from(joined));
    }
    None
}

/// The theme file's path under a given environment lookup:
/// `<home>/.config/rrg/theme.toml`, or `None` when no home
/// directory resolves (then there is nowhere to look, and
/// the defaults apply).
fn theme_path_with(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    home_dir_with(get).map(|home| home.join(".config").join("rrg").join("theme.toml"))
}

/// The theme file's path: `<home>/.config/rrg/theme.toml`
/// with the home directory resolved as `home_dir_with`
/// describes. This deliberately does NOT derive from
/// `rrg::tier2::user_profile_dir()`: that library helper is
/// `HOME`-only by design on its side, which on Windows
/// silently resolves to nothing and would leave a valid
/// theme file invisible.
pub fn theme_path() -> Option<PathBuf> {
    theme_path_with(&|name| std::env::var_os(name))
}

/// Load the theme from its default location. A missing
/// file is the ordinary no-theme case, not an error.
pub fn load() -> LoadedTheme {
    load_with(&|name| std::env::var_os(name))
}

/// `load` over an injectable environment lookup.
fn load_with(get: &dyn Fn(&str) -> Option<OsString>) -> LoadedTheme {
    match theme_path_with(get) {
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
/// group in `Group::ALL` order. When the defaults are in
/// use because no file was loaded, the source line says
/// why: the path that was checked, or that no home
/// directory could be resolved — a theme file must never
/// be silently ignored again.
pub fn format_listing(loaded: &LoadedTheme) -> String {
    let mut out = String::new();
    match (&loaded.source, loaded.invalid, &loaded.checked_path) {
        (Some(path), false, _) => {
            out.push_str(&format!("theme: {}\n", path.display()));
        }
        (Some(path), true, _) => {
            out.push_str(&format!(
                "theme: {} (invalid, using defaults)\n",
                path.display()
            ));
        }
        (None, _, Some(path)) => {
            out.push_str(&format!(
                "theme: built-in defaults (no theme.toml at {})\n",
                path.display()
            ));
        }
        (None, _, None) => {
            out.push_str("theme: built-in defaults (no home directory could be resolved)\n");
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
        let path = dir.join("no-such-theme.toml");
        let loaded = load_from_path(&path);
        assert!(!loaded.invalid);
        assert_eq!(loaded.source, None);
        // The checked path is remembered, so `--theme` can
        // say where it looked instead of staying silent.
        assert_eq!(loaded.checked_path, Some(path));
        assert_eq!(loaded.theme, Theme::built_in());
    }

    #[test]
    fn listing_with_no_file_lists_all_ten_groups_at_defaults() {
        // `built_in()` is the no-home-directory outcome, and
        // its header line says so.
        let listing = format_listing(&LoadedTheme::built_in());
        let lines: Vec<&str> = listing.lines().collect();
        assert_eq!(lines.len(), 11);
        assert_eq!(
            lines[0],
            "theme: built-in defaults (no home directory could be resolved)"
        );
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
            Some(PathBuf::from("/home/jo/.config/rrg/theme.toml"))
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
            Some(PathBuf::from("C:\\Users\\ncode/.config/rrg/theme.toml"))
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
    fn listing_names_the_checked_path_when_no_file_was_there() {
        let dir = std::env::temp_dir().join(format!("rrg-theme-test-{}", std::process::id()));
        let path = dir.join("no-such-theme.toml");
        let expected = format!(
            "theme: built-in defaults (no theme.toml at {})",
            path.display()
        );
        let listing = format_listing(&load_from_path(&path));
        assert_eq!(listing.lines().next(), Some(expected.as_str()));
    }

    /// A temp home directory holding a theme.toml that sets
    /// keyword to green; returns (home, theme file).
    fn write_theme_home(tag: &str) -> (PathBuf, PathBuf) {
        let home =
            std::env::temp_dir().join(format!("rrg-theme-home-{}-{tag}", std::process::id()));
        let rrg_dir = home.join(".config").join("rrg");
        std::fs::create_dir_all(&rrg_dir).unwrap();
        let theme_file = rrg_dir.join("theme.toml");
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
        let listing = format_listing(&loaded);
        assert!(listing.starts_with(&format!("theme: {}\n", theme_file.display())));
        assert!(listing.contains("keyword = green\n"));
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
        assert!(format_listing(&loaded).contains("keyword = green\n"));
        std::fs::remove_dir_all(&home).ok();
    }
}

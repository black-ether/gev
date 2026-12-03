//! Module D: CLI structure extraction.
//!
//! `flag_scan.py` and `command_scan.py` combined into one module.
//! It extracts the commands, subcommands, flags, short aliases,
//! parameters, types, defaults, source locations, and
//! command-to-flag relationships that a source file *declares* for
//! its own CLI, for the same language/framework scope as the
//! prototypes:
//!
//! * PowerShell: `param(...)` blocks (flags) and `switch` dispatch
//!   (commands);
//! * Python: argparse (`add_argument` / `add_parser`) and click
//!   (`@click.option` / `@click.command` / `@click.group`);
//! * Go: `flag`/`pflag` package and FlagSet calls, cobra `Use:`, and
//!   hand-rolled `switch` case dispatch;
//! * JS/TS: commander/yargs `.option(...)` and `.command(...)`;
//! * Rust: clap builder (`Arg::new`, `Command::new`) and derive
//!   (`#[arg]` fields, `#[derive(Subcommand)]` enums);
//! * Shell: `case` dispatch on the command argument.
//!
//! Every record carries an [`Evidence`] value. *Observed* means the
//! declaration itself was directly read (a registration call, a
//! decorator, a derive field, a `param` entry). *Heuristic* means
//! the record was inferred from a dispatch shape whose meaning is
//! conventional rather than declared: shell `case` subjects,
//! PowerShell `switch` labels (a status switch looks identical), Go
//! hand-rolled case labels, and Go flags reached through a FlagSet
//! variable collected by a first pass. Names carry a
//! [`NameSource`]: explicit in the source, or derived by a rule
//! (clap's kebab-casing of a field/variant name, click's use of the
//! decorated function's name).
//!
//! Coverage is never claimed complete: `coverage_notes` records why
//! (dynamic registration, multi-line calls contributing only their
//! opening line, unsupported frameworks, and the per-language limits
//! inherited from the prototypes).

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use super::common::{LineRange, SourceInput};

/// Whether a record was directly observed or heuristically inferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// A declarative registration read directly from the source.
    Observed,
    /// Inferred from a dispatch shape or a first-pass collection.
    Heuristic,
}

/// Whether a name was written in the source or derived by a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NameSource {
    /// The name appears literally in the declaration.
    Explicit,
    /// Derived (kebab-casing, function-name conversion, ...).
    Derived,
}

/// What kind of command a record describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandKind {
    /// A top-level command (click command, cobra root, ...).
    Command,
    /// A subcommand of another command.
    Subcommand,
    /// A command group (click group).
    Group,
    /// A dispatch label (shell `case`, PowerShell `switch`, Go
    /// hand-rolled switch): a name the program dispatches on, whose
    /// status as a "command" is conventional.
    Dispatch,
}

/// A positional parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliParameter {
    /// Parameter name (placeholder text without brackets).
    pub name: String,
    /// The placeholder as written, when any (`<file>`, `[dir]`).
    pub placeholder: Option<String>,
    /// True for `<...>` placeholders and argparse positionals
    /// without an optional marker.
    pub required: bool,
    /// Where it was declared.
    pub range: LineRange,
    /// Owning command index in [`CliExtraction::commands`], when the
    /// parameter belongs to a command rather than the program.
    pub command: Option<usize>,
}

/// One declared flag / option / named parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliFlag {
    /// Long name without leading dashes (`port` for `--port`; the
    /// bare name for Go flags and clap builder ids). PowerShell
    /// parameters store their `$Name` here without the `$`.
    pub long: Option<String>,
    /// Short alias without the dash (`p` for `-p`).
    pub short: Option<String>,
    /// Display form as a user would type it (`--port`, `-p`,
    /// `$Force`).
    pub display: String,
    /// Value placeholder (`<n>` in `--port <n>`), when written.
    pub value_name: Option<String>,
    /// Declared value type, when the framework writes one on the
    /// declaration (PowerShell `[string]`, Go `flag.String`,
    /// clap field types, argparse `type=`).
    pub value_type: Option<String>,
    /// Default value literal, when written on the declaration line.
    pub default: Option<String>,
    /// Declaration lines.
    pub range: LineRange,
    /// Owning command index, when a relationship is known (click
    /// options inside a command's decorator span, argparse options
    /// on a subparser variable).
    pub command: Option<usize>,
    /// Framework that declared it (`argparse`, `click`, `clap`,
    /// `cobra`, `flag`, `commander/yargs`, `powershell`, ...).
    pub framework: String,
    /// Observed vs heuristic.
    pub evidence: Evidence,
    /// Explicit vs derived name.
    pub name_source: NameSource,
}

/// One declared command or subcommand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliCommand {
    /// Command name.
    pub name: String,
    /// Command / subcommand / group / dispatch label.
    pub kind: CommandKind,
    /// Declaration lines (for click: decorator through function
    /// end; for switch/case dispatch: the whole dispatch block; for
    /// clap enums: the whole enum).
    pub range: LineRange,
    /// Parent command index, when a hierarchy is directly known.
    pub parent: Option<usize>,
    /// Alternate names directly observed (shell `name|alias`
    /// alternatives after the first).
    pub aliases: Vec<String>,
    /// Positional parameters declared with the command.
    pub parameters: Vec<CliParameter>,
    /// Framework that declared it.
    pub framework: String,
    /// Observed vs heuristic.
    pub evidence: Evidence,
    /// Explicit vs derived name.
    pub name_source: NameSource,
}

/// Whether a group holds flags or commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    /// A flag section (the prototypes' GAP-grouped flag lines, a
    /// PowerShell `param` block, or one clap derive struct).
    FlagSection,
    /// A command section (GAP-grouped command lines).
    CommandSection,
}

/// A section grouping declarations, mirroring the prototypes'
/// section concept (runs of declaration lines with gaps of at most
/// 8 lines, or one structural block).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliGroup {
    /// Flag or command section.
    pub kind: GroupKind,
    /// Section lines.
    pub range: LineRange,
    /// Indices into [`CliExtraction::flags`] (flag sections).
    pub flags: Vec<usize>,
    /// Indices into [`CliExtraction::commands`] (command sections).
    pub commands: Vec<usize>,
}

/// Complete Module D result for one source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliExtraction {
    /// Canonical language id used, when known.
    pub language: Option<String>,
    /// False when the language is outside the module's scope.
    pub supported: bool,
    /// Declared commands/subcommands, in source order.
    pub commands: Vec<CliCommand>,
    /// Declared flags, in source order.
    pub flags: Vec<CliFlag>,
    /// Program-level positional parameters (not owned by a command).
    pub parameters: Vec<CliParameter>,
    /// Flag/command sections.
    pub groups: Vec<CliGroup>,
    /// Why coverage may be incomplete. Always non-empty for a
    /// supported language: static extraction cannot rule out
    /// dynamic registration.
    pub coverage_notes: Vec<String>,
}

const GAP: usize = 8;

fn kebab(name: &str) -> String {
    // command_scan's kebab: CamelCase and snake_case -> kebab-case.
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('-');
            }
            out.extend(c.to_lowercase());
        } else if c == '_' {
            out.push('-');
        } else {
            out.push(c);
        }
    }
    out
}

/// Group (line, member indices) matches whose lines are within
/// `GAP` of each other, mirroring the prototypes' `group_matches`.
fn group_lines(matches: &[(usize, Vec<usize>)]) -> Vec<(usize, usize, Vec<usize>)> {
    let mut groups: Vec<(usize, usize, Vec<usize>)> = Vec::new();
    for (line, members) in matches {
        match groups.last_mut() {
            Some((_, end, acc)) if *line - *end <= GAP => {
                *end = *line;
                for m in members {
                    if !acc.contains(m) {
                        acc.push(*m);
                    }
                }
            }
            _ => groups.push((*line, *line, members.clone())),
        }
    }
    groups
}

fn first_word(s: &str) -> &str {
    s.split_whitespace().next().unwrap_or("")
}

/// Parse the parameter placeholders after a command name in a
/// `Use:`/`.command(...)` string: `<file>` required, `[dir]`
/// optional, bare words required positionals.
fn parse_use_parameters(rest: &str, line: usize, command: Option<usize>) -> Vec<CliParameter> {
    rest.split_whitespace()
        .map(|tok| {
            let required = !tok.starts_with('[');
            let name = tok
                .trim_matches(|c| c == '<' || c == '>' || c == '[' || c == ']')
                .to_string();
            CliParameter {
                name,
                placeholder: Some(tok.to_string()),
                required,
                range: LineRange::new(line, line),
                command,
            }
        })
        .collect()
}

// ------------------------------------------------------------------
// Detectors
// ------------------------------------------------------------------

struct Out {
    flags: Vec<CliFlag>,
    commands: Vec<CliCommand>,
    parameters: Vec<CliParameter>,
    groups: Vec<CliGroup>,
}

impl Out {
    fn new() -> Self {
        Self {
            flags: Vec::new(),
            commands: Vec::new(),
            parameters: Vec::new(),
            groups: Vec::new(),
        }
    }

    fn merge(&mut self, other: Out) {
        let flag_offset = self.flags.len();
        let command_offset = self.commands.len();
        for mut flag in other.flags {
            if let Some(c) = flag.command {
                flag.command = Some(c + command_offset);
            }
            self.flags.push(flag);
        }
        for mut command in other.commands {
            if let Some(p) = command.parent {
                command.parent = Some(p + command_offset);
            }
            for param in command.parameters.iter_mut() {
                if let Some(c) = param.command {
                    param.command = Some(c + command_offset);
                }
            }
            self.commands.push(command);
        }
        for mut param in other.parameters {
            if let Some(c) = param.command {
                param.command = Some(c + command_offset);
            }
            self.parameters.push(param);
        }
        for mut group in other.groups {
            group.flags.iter_mut().for_each(|i| *i += flag_offset);
            group.commands.iter_mut().for_each(|i| *i += command_offset);
            self.groups.push(group);
        }
    }

    fn gap_groups(
        &mut self,
        kind: GroupKind,
        flag_matches: &[(usize, Vec<usize>)],
        command_matches: &[(usize, Vec<usize>)],
    ) {
        for (start, end, members) in group_lines(flag_matches) {
            self.groups.push(CliGroup {
                kind,
                range: LineRange::new(start, end),
                flags: members,
                commands: Vec::new(),
            });
        }
        for (start, end, members) in group_lines(command_matches) {
            self.groups.push(CliGroup {
                kind,
                range: LineRange::new(start, end),
                flags: Vec::new(),
                commands: members,
            });
        }
    }
}

fn quoted2(caps: &regex::Captures<'_>) -> String {
    caps.get(1)
        .or_else(|| caps.get(2))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default()
}

// ---------------- PowerShell ----------------

static RE_PS_PARAM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*param\s*\(").unwrap());
static RE_PS_DECL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[([A-Za-z]+(?:\[\])?)\]\s*\$([A-Za-z_]\w*)").unwrap());
static RE_PS_SWITCH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*switch\s+(?:-\w+\s+)*\(.*\)\s*\{").unwrap());
static RE_PS_CASE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^\s*['"]([^'"]+)['"]\s*\{"#).unwrap());

fn ps_default_after(line: &str, from: usize) -> Option<String> {
    let rest = line[from..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let mut depth = 0i32;
    let mut out = String::new();
    for c in rest.chars() {
        match c {
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            ',' if depth == 0 => break,
            _ => {}
        }
        out.push(c);
    }
    let value = out.trim().to_string();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn detect_powershell(lines: &[String]) -> Out {
    let mut out = Out::new();
    // Flags: param(...) blocks.
    let mut i = 0;
    while i < lines.len() {
        if !RE_PS_PARAM.is_match(&lines[i]) {
            i += 1;
            continue;
        }
        let mut depth = 0i32;
        let mut j = i;
        while j < lines.len() {
            depth += lines[j].matches('(').count() as i32 - lines[j].matches(')').count() as i32;
            if depth <= 0 {
                break;
            }
            j += 1;
        }
        let end = j.min(lines.len() - 1);
        let mut members = Vec::new();
        for (k, line) in lines.iter().enumerate().take(end + 1).skip(i) {
            for cap in RE_PS_DECL.captures_iter(line) {
                let name = cap[2].to_string();
                if out.flags.iter().any(|f| f.display == format!("${name}")) {
                    continue;
                }
                let default = cap.get(0).and_then(|m| ps_default_after(line, m.end()));
                members.push(out.flags.len());
                out.flags.push(CliFlag {
                    long: Some(name.clone()),
                    short: None,
                    display: format!("${name}"),
                    value_name: None,
                    value_type: Some(cap[1].to_string()),
                    default,
                    range: LineRange::new(k + 1, k + 1),
                    command: None,
                    framework: "powershell".to_string(),
                    evidence: Evidence::Observed,
                    name_source: NameSource::Explicit,
                });
            }
        }
        if !members.is_empty() {
            out.groups.push(CliGroup {
                kind: GroupKind::FlagSection,
                range: LineRange::new(i + 1, end + 1),
                flags: members,
                commands: Vec::new(),
            });
        }
        i = end + 1;
    }
    // Commands: switch dispatch (heuristic — a status switch has the
    // same shape; the prototype documents this).
    let mut i = 0;
    while i < lines.len() {
        if !RE_PS_SWITCH.is_match(&lines[i]) {
            i += 1;
            continue;
        }
        let mut depth = 0i32;
        let mut j = i;
        let mut members: Vec<usize> = Vec::new();
        while j < lines.len() {
            if depth == 1 && j > i {
                if let Some(cap) = RE_PS_CASE.captures(&lines[j]) {
                    let label = cap[1].to_string();
                    if label.to_lowercase() != "default"
                        && !members.iter().any(|&m| out.commands[m].name == label)
                    {
                        members.push(out.commands.len());
                        out.commands.push(CliCommand {
                            name: label,
                            kind: CommandKind::Dispatch,
                            range: LineRange::new(j + 1, j + 1),
                            parent: None,
                            aliases: Vec::new(),
                            parameters: Vec::new(),
                            framework: "powershell-switch".to_string(),
                            evidence: Evidence::Heuristic,
                            name_source: NameSource::Explicit,
                        });
                    }
                }
            }
            depth += lines[j].matches('{').count() as i32 - lines[j].matches('}').count() as i32;
            if depth <= 0 && j > i {
                break;
            }
            j += 1;
        }
        let end = j.min(lines.len() - 1);
        if !members.is_empty() {
            for &m in &members {
                out.commands[m].range = LineRange::new(i + 1, end + 1);
            }
            out.groups.push(CliGroup {
                kind: GroupKind::CommandSection,
                range: LineRange::new(i + 1, end + 1),
                flags: Vec::new(),
                commands: members,
            });
        }
        i = end + 1;
    }
    out
}

// ---------------- Python ----------------

static RE_PY_FLAG_STR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""(--?[A-Za-z0-9][A-Za-z0-9_-]*)"|'(--?[A-Za-z0-9][A-Za-z0-9_-]*)'"#).unwrap()
});
static RE_PY_ANY_STR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""([^"]+)"|'([^']+)'"#).unwrap());
static RE_ADD_PARSER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\.add_parser\(\s*(?:"([^"]+)"|'([^']+)')"#).unwrap());
static RE_ADD_PARSER_ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(\w+)\s*=\s*[\w.]*\.add_parser\(\s*(?:"([^"]+)"|'([^']+)')"#).unwrap()
});
static RE_ADD_SUBPARSERS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\.add_subparsers\(").unwrap());
static RE_CLICK_NAMED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"@(?:click|\w+)\.(?:command|group)\(\s*(?:"([^"]+)"|'([^']+)')"#).unwrap()
});
static RE_CLICK_BARE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"@(?:click|\w+)\.(?:command|group)\(\s*\)").unwrap());
static RE_DEF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*def\s+([A-Za-z_]\w*)\s*\(").unwrap());
static RE_RECEIVER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*([\w.]+)\s*\.\s*(?:add_argument|option|argument)\s*\(").unwrap()
});
static RE_ARGPARSE_TYPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\btype\s*=\s*([A-Za-z_][\w.]*)").unwrap());
static RE_DEFAULT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bdefault\s*=\s*("[^"]*"|'[^']*'|[^\s,)]+)"#).unwrap());

fn py_func_end(lines: &[String], def_idx: usize) -> usize {
    let indent = lines[def_idx].len() - lines[def_idx].trim_start().len();
    let mut end = def_idx;
    for (k, line) in lines.iter().enumerate().skip(def_idx + 1) {
        if line.trim().is_empty() {
            continue;
        }
        if line.len() - line.trim_start().len() <= indent {
            break;
        }
        end = k;
    }
    end
}

fn detect_python(lines: &[String]) -> Out {
    let mut out = Out::new();

    // Click commands first, so click flags can be associated.
    let mut click_ranges: Vec<(usize, usize, usize)> = Vec::new(); // (cmd idx, start0, end0)
    for (idx, line) in lines.iter().enumerate() {
        let named = RE_CLICK_NAMED.captures(line);
        let bare = if named.is_none() {
            RE_CLICK_BARE.is_match(line)
        } else {
            false
        };
        if named.is_none() && !bare {
            continue;
        }
        let mut name = named.as_ref().map(quoted2);
        let is_group = line.contains(".group(");
        // Find the decorated function.
        let mut def_idx = None;
        let mut def_name = None;
        let mut paren_depth = 0i32;
        for k in idx + 1..(idx + 81).min(lines.len()) {
            if paren_depth == 0 {
                if let Some(dm) = RE_DEF.captures(&lines[k]) {
                    def_idx = Some(k);
                    def_name = Some(dm[1].to_string());
                    break;
                }
                let stripped = lines[k].trim();
                if !stripped.is_empty() && !stripped.starts_with('@') {
                    break;
                }
            }
            paren_depth +=
                lines[k].matches('(').count() as i32 - lines[k].matches(')').count() as i32;
        }
        if name.is_none() {
            name = def_name.as_ref().map(|n| kebab(n));
        }
        let Some(name) = name else { continue };
        let end = def_idx.map(|d| py_func_end(lines, d)).unwrap_or(idx);
        let cmd_idx = out.commands.len();
        out.commands.push(CliCommand {
            name,
            kind: if is_group {
                CommandKind::Group
            } else {
                CommandKind::Command
            },
            range: LineRange::new(idx + 1, end + 1),
            parent: None,
            aliases: Vec::new(),
            parameters: Vec::new(),
            framework: "click".to_string(),
            evidence: Evidence::Observed,
            name_source: if named.is_some() {
                NameSource::Explicit
            } else {
                NameSource::Derived
            },
        });
        click_ranges.push((cmd_idx, idx, end));
    }

    // argparse subcommands + the variable each is assigned to.
    let mut var_to_command: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut parser_matches: Vec<(usize, Vec<usize>)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if let Some(cap) = RE_ADD_PARSER_ASSIGN.captures(line) {
            let var = cap[1].to_string();
            let name = cap
                .get(3)
                .or_else(|| cap.get(4))
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            let cmd_idx = out.commands.len();
            out.commands.push(CliCommand {
                name,
                kind: CommandKind::Subcommand,
                range: LineRange::new(idx + 1, idx + 1),
                parent: None,
                aliases: Vec::new(),
                parameters: Vec::new(),
                framework: "argparse".to_string(),
                evidence: Evidence::Observed,
                name_source: NameSource::Explicit,
            });
            var_to_command.insert(var, cmd_idx);
            parser_matches.push((idx + 1, vec![cmd_idx]));
            continue;
        }
        let toks: Vec<usize> = RE_ADD_PARSER
            .captures_iter(line)
            .map(|cap| {
                let cmd_idx = out.commands.len();
                out.commands.push(CliCommand {
                    name: quoted2(&cap),
                    kind: CommandKind::Subcommand,
                    range: LineRange::new(idx + 1, idx + 1),
                    parent: None,
                    aliases: Vec::new(),
                    parameters: Vec::new(),
                    framework: "argparse".to_string(),
                    evidence: Evidence::Observed,
                    name_source: NameSource::Explicit,
                });
                cmd_idx
            })
            .collect();
        if !toks.is_empty() {
            parser_matches.push((idx + 1, toks));
        }
    }
    // Command sections, extended up to a preceding add_subparsers line.
    for (start, end, members) in group_lines(&parser_matches) {
        let mut group_start = start;
        for k in (start.saturating_sub(3)..start - 1).rev() {
            if RE_ADD_SUBPARSERS.is_match(&lines[k - 1]) {
                group_start = k;
                break;
            }
        }
        out.groups.push(CliGroup {
            kind: GroupKind::CommandSection,
            range: LineRange::new(group_start, end),
            flags: Vec::new(),
            commands: members,
        });
    }

    // Flags and positional parameters.
    let mut flag_matches: Vec<(usize, Vec<usize>)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let is_add_argument = line.contains("add_argument(");
        let is_option = line.contains("option(");
        let is_argument = line.contains("argument(") && !is_add_argument;
        if !is_add_argument && !is_option && !is_argument {
            continue;
        }
        let framework = if is_add_argument { "argparse" } else { "click" };
        // Owning command: subparser variable, else click span.
        let mut owner: Option<usize> = None;
        if let Some(cap) = RE_RECEIVER.captures(line) {
            let receiver = cap[1].rsplit('.').next().unwrap_or("");
            owner = var_to_command.get(receiver).copied();
        }
        if owner.is_none() {
            for &(cmd_idx, start, end) in &click_ranges {
                if idx >= start && idx <= end {
                    owner = Some(cmd_idx);
                    break;
                }
            }
        }
        let tokens: Vec<String> = RE_PY_FLAG_STR
            .captures_iter(line)
            .map(|c| quoted2(&c))
            .collect();
        if tokens.is_empty() {
            // A positional parameter: the first string literal.
            if let Some(cap) = RE_PY_ANY_STR.captures(line) {
                let param = CliParameter {
                    name: quoted2(&cap),
                    placeholder: None,
                    required: true,
                    range: LineRange::new(idx + 1, idx + 1),
                    command: owner,
                };
                match owner {
                    Some(c) => out.commands[c].parameters.push(param),
                    None => out.parameters.push(param),
                }
            }
            continue;
        }
        let long = tokens
            .iter()
            .find(|t| t.starts_with("--"))
            .map(|t| t[2..].to_string());
        let short = tokens
            .iter()
            .find(|t| t.starts_with('-') && !t.starts_with("--") && t.len() == 2)
            .map(|t| t[1..].to_string());
        let display = tokens
            .iter()
            .find(|t| t.starts_with("--"))
            .cloned()
            .unwrap_or_else(|| tokens[0].clone());
        let flag_idx = out.flags.len();
        out.flags.push(CliFlag {
            long,
            short,
            display,
            value_name: None,
            value_type: RE_ARGPARSE_TYPE.captures(line).map(|c| c[1].to_string()),
            default: RE_DEFAULT.captures(line).map(|c| c[1].to_string()),
            range: LineRange::new(idx + 1, idx + 1),
            command: owner,
            framework: framework.to_string(),
            evidence: Evidence::Observed,
            name_source: NameSource::Explicit,
        });
        flag_matches.push((idx + 1, vec![flag_idx]));
    }
    out.gap_groups(GroupKind::FlagSection, &flag_matches, &[]);
    out
}
// ---------------- Go ----------------

static RE_GO_FLAGSET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|\s)([A-Za-z_]\w*)\s*:?=\s*(?:flag|pflag)\.NewFlagSet\s*\(").unwrap()
});
static RE_GO_FLAGSET_VAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*var\s+([A-Za-z_]\w*)\b[^=]*=\s*(?:flag|pflag)\.NewFlagSet\s*\(").unwrap()
});
static RE_GO_CASE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bcase\s+((?:"[^"]*"\s*,?\s*)+):"#).unwrap());
static RE_GO_STR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""([^"]*)""#).unwrap());
static RE_COBRA_USE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bUse\s*:\s*"([^"]+)""#).unwrap());

fn go_value_type(method: &str) -> Option<String> {
    Some(
        match method {
            "String" | "Text" => "string",
            "Bool" => "bool",
            "Int" => "int",
            "Int64" => "int64",
            "Uint" => "uint",
            "Uint64" => "uint64",
            "Float64" => "float64",
            "Duration" => "duration",
            _ => return None,
        }
        .to_string(),
    )
}

fn detect_go(lines: &[String]) -> Out {
    let mut out = Out::new();

    // Pass 1: FlagSet variables.
    let mut flagset_vars: Vec<String> = Vec::new();
    for line in lines {
        if let Some(cap) = RE_GO_FLAGSET_VAR.captures(line) {
            let v = cap[1].to_string();
            if !flagset_vars.contains(&v) {
                flagset_vars.push(v);
            }
        }
        for cap in RE_GO_FLAGSET.captures_iter(line) {
            let v = cap[1].to_string();
            if !flagset_vars.contains(&v) {
                flagset_vars.push(v);
            }
        }
    }

    // Pass 2: flag calls on known receivers.
    let mut receivers = vec![
        "flag".to_string(),
        "pflag".to_string(),
        "flag.CommandLine".to_string(),
        "pflag.CommandLine".to_string(),
    ];
    for v in &flagset_vars {
        receivers.push(v.clone());
    }
    let alternation = receivers
        .iter()
        .map(|r| regex::escape(r))
        .collect::<Vec<_>>()
        .join("|");
    let call_re = Regex::new(&format!(
        r#"\b({alternation})\.(String|Bool|Int|Int64|Uint|Uint64|Float64|Duration|Text|Var|Func)(Var)?\s*\(\s*(?:[^,"]+,\s*)?"([^"]+)"(?:\s*,\s*("[^"]*"|[^,)]*))?"#
    ))
    .unwrap();
    let mut flag_matches: Vec<(usize, Vec<usize>)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let mut toks = Vec::new();
        for cap in call_re.captures_iter(line) {
            let receiver = cap[1].to_string();
            let method = cap[2].to_string();
            let name = cap[4].to_string();
            let default = cap.get(5).map(|m| {
                let raw = m.as_str().trim().to_string();
                if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
                    raw[1..raw.len() - 1].to_string()
                } else {
                    raw
                }
            });
            let observed = matches!(
                receiver.as_str(),
                "flag" | "pflag" | "flag.CommandLine" | "pflag.CommandLine"
            );
            let flag_idx = out.flags.len();
            out.flags.push(CliFlag {
                long: Some(name.clone()),
                short: None,
                display: format!("-{name}"),
                value_name: None,
                value_type: go_value_type(&method),
                default,
                range: LineRange::new(idx + 1, idx + 1),
                command: None,
                framework: if receiver.starts_with("pflag") {
                    "pflag"
                } else {
                    "flag"
                }
                .to_string(),
                evidence: if observed {
                    Evidence::Observed
                } else {
                    Evidence::Heuristic
                },
                name_source: NameSource::Explicit,
            });
            toks.push(flag_idx);
        }
        if !toks.is_empty() {
            flag_matches.push((idx + 1, toks));
        }
    }
    out.gap_groups(GroupKind::FlagSection, &flag_matches, &[]);

    // Hand-rolled dispatch: case labels that are strings. Dashed
    // labels are flags; plain words are dispatch commands (the flag
    // prototype explicitly defers those to the command side).
    let mut flag_matches: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut command_matches: Vec<(usize, Vec<usize>)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let Some(cap) = RE_GO_CASE.captures(line) else {
            continue;
        };
        for lit in RE_GO_STR.captures_iter(&cap[1]) {
            let token = lit[1].to_string();
            if token.starts_with('-') {
                let flag_idx = out.flags.len();
                out.flags.push(CliFlag {
                    long: Some(token.trim_start_matches('-').to_string()),
                    short: None,
                    display: token,
                    value_name: None,
                    value_type: None,
                    default: None,
                    range: LineRange::new(idx + 1, idx + 1),
                    command: None,
                    framework: "go-dispatch".to_string(),
                    evidence: Evidence::Heuristic,
                    name_source: NameSource::Explicit,
                });
                flag_matches.push((idx + 1, vec![flag_idx]));
            } else if !token.is_empty() {
                let cmd_idx = out.commands.len();
                out.commands.push(CliCommand {
                    name: token,
                    kind: CommandKind::Dispatch,
                    range: LineRange::new(idx + 1, idx + 1),
                    parent: None,
                    aliases: Vec::new(),
                    parameters: Vec::new(),
                    framework: "go-dispatch".to_string(),
                    evidence: Evidence::Heuristic,
                    name_source: NameSource::Explicit,
                });
                command_matches.push((idx + 1, vec![cmd_idx]));
            }
        }
    }
    out.gap_groups(GroupKind::FlagSection, &flag_matches, &[]);
    out.gap_groups(GroupKind::CommandSection, &[], &command_matches);

    // Cobra commands.
    let mut cobra_matches: Vec<(usize, Vec<usize>)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let Some(cap) = RE_COBRA_USE.captures(line) else {
            continue;
        };
        let use_str = cap[1].to_string();
        let name = first_word(&use_str).to_string();
        if name.is_empty() {
            continue;
        }
        let cmd_idx = out.commands.len();
        let rest = use_str[name.len()..].trim().to_string();
        let parameters = parse_use_parameters(&rest, idx + 1, Some(cmd_idx));
        out.commands.push(CliCommand {
            name,
            kind: CommandKind::Command,
            range: LineRange::new(idx + 1, idx + 1),
            parent: None,
            aliases: Vec::new(),
            parameters,
            framework: "cobra".to_string(),
            evidence: Evidence::Observed,
            name_source: NameSource::Explicit,
        });
        cobra_matches.push((idx + 1, vec![cmd_idx]));
    }
    out.gap_groups(GroupKind::CommandSection, &[], &cobra_matches);
    out
}

// ---------------- Rust (clap) ----------------

static RE_RS_ARG_NEW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"Arg::new\("([^"]+)"\)"#).unwrap());
static RE_RS_DERIVE_PARSER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"#\[derive\([^)]*\b(?:Parser|Args)\b").unwrap());
static RE_RS_DERIVE_SUBCOMMAND: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"#\[derive\([^)]*\bSubcommand\b").unwrap());
static RE_RS_ARG_ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"#\[arg\(([^)]*)\)\]").unwrap());
static RE_RS_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:pub\s+)?([a-z_][a-z0-9_]*)\s*:\s*(.+?)\s*,?\s*$").unwrap()
});
static RE_RS_LONG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\blong\s*=\s*"([^"]+)""#).unwrap());
static RE_RS_SHORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bshort\s*=\s*'(.)'").unwrap());
static RE_RS_SHORT_BARE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|,)\s*short\s*(?:,|$)").unwrap());
static RE_RS_STRUCT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bstruct\s+\w+\s*\{").unwrap());
static RE_RS_ENUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\benum\s+\w+\s*\{").unwrap());
static RE_RS_VARIANT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*([A-Z][A-Za-z0-9_]*)\s*(?:\{|,|\(|$)").unwrap());
static RE_RS_BUILDER_CMD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\.subcommand\(\s*Command::new\(\s*"([^"]+)""#).unwrap());
static RE_RS_DEFAULT_VALUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bdefault_value(?:_t)?\s*=\s*("[^"]*"|[^\s,\)]+)"#).unwrap());

fn brace_end(lines: &[String], start: usize) -> usize {
    let mut depth = 0i32;
    for (k, line) in lines.iter().enumerate().skip(start) {
        depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
        if depth <= 0 && k > start {
            return k;
        }
    }
    lines.len() - 1
}

fn detect_rust(lines: &[String]) -> Out {
    let mut out = Out::new();

    // Builder flags: Arg::new("name").
    let mut flag_matches: Vec<(usize, Vec<usize>)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let toks: Vec<usize> = RE_RS_ARG_NEW
            .captures_iter(line)
            .map(|cap| {
                let name = cap[1].to_string();
                let flag_idx = out.flags.len();
                out.flags.push(CliFlag {
                    long: Some(name.clone()),
                    short: None,
                    display: format!("--{name}"),
                    value_name: None,
                    value_type: None,
                    default: None,
                    range: LineRange::new(idx + 1, idx + 1),
                    command: None,
                    framework: "clap-builder".to_string(),
                    evidence: Evidence::Observed,
                    name_source: NameSource::Explicit,
                });
                flag_idx
            })
            .collect();
        if !toks.is_empty() {
            flag_matches.push((idx + 1, toks));
        }
    }
    out.gap_groups(GroupKind::FlagSection, &flag_matches, &[]);

    // Builder commands: .subcommand(Command::new("name")).
    let mut cmd_matches: Vec<(usize, Vec<usize>)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let toks: Vec<usize> = RE_RS_BUILDER_CMD
            .captures_iter(line)
            .map(|cap| {
                let cmd_idx = out.commands.len();
                out.commands.push(CliCommand {
                    name: cap[1].to_string(),
                    kind: CommandKind::Subcommand,
                    range: LineRange::new(idx + 1, idx + 1),
                    parent: None,
                    aliases: Vec::new(),
                    parameters: Vec::new(),
                    framework: "clap-builder".to_string(),
                    evidence: Evidence::Observed,
                    name_source: NameSource::Explicit,
                });
                cmd_idx
            })
            .collect();
        if !toks.is_empty() {
            cmd_matches.push((idx + 1, toks));
        }
    }
    out.gap_groups(GroupKind::CommandSection, &[], &cmd_matches);

    // Derive flags: structs under #[derive(... Parser/Args ...)].
    for (idx, line) in lines.iter().enumerate() {
        if !RE_RS_DERIVE_PARSER.is_match(line) {
            continue;
        }
        let mut struct_idx = None;
        for k in idx..(idx + 6).min(lines.len()) {
            if RE_RS_STRUCT.is_match(&lines[k]) {
                struct_idx = Some(k);
                break;
            }
        }
        let Some(struct_idx) = struct_idx else {
            continue;
        };
        let end = brace_end(lines, struct_idx);
        let mut members = Vec::new();
        let mut pending_attr: Option<String> = None;
        for k in struct_idx + 1..end {
            if let Some(cap) = RE_RS_ARG_ATTR.captures(&lines[k]) {
                pending_attr = Some(cap[1].to_string());
                continue;
            }
            if lines[k].trim_start().starts_with("#[") {
                continue;
            }
            let Some(field) = RE_RS_FIELD.captures(&lines[k]) else {
                continue;
            };
            let Some(attr) = pending_attr.take() else {
                continue;
            };
            if attr.contains("subcommand") || attr.contains("flatten") {
                continue;
            }
            let field_name = field[1].to_string();
            let (long, name_source) = match RE_RS_LONG.captures(&attr) {
                Some(cap) => (cap[1].to_string(), NameSource::Explicit),
                None => (kebab(&field_name), NameSource::Derived),
            };
            let short = match RE_RS_SHORT.captures(&attr) {
                Some(cap) => Some(cap[1].to_string()),
                None if RE_RS_SHORT_BARE.is_match(&attr) => {
                    field_name.chars().next().map(|c| c.to_string())
                }
                None => None,
            };
            members.push(out.flags.len());
            out.flags.push(CliFlag {
                long: Some(long.clone()),
                short,
                display: format!("--{long}"),
                value_name: None,
                value_type: Some(field[2].trim().trim_end_matches(',').trim().to_string()),
                default: RE_RS_DEFAULT_VALUE
                    .captures(&attr)
                    .map(|c| c[1].to_string()),
                range: LineRange::new(k + 1, k + 1),
                command: None,
                framework: "clap-derive".to_string(),
                evidence: Evidence::Observed,
                name_source,
            });
        }
        if !members.is_empty() {
            out.groups.push(CliGroup {
                kind: GroupKind::FlagSection,
                range: LineRange::new(idx + 1, end + 1),
                flags: members,
                commands: Vec::new(),
            });
        }
    }

    // Derive commands: variants of #[derive(Subcommand)] enums.
    for (idx, line) in lines.iter().enumerate() {
        if !RE_RS_DERIVE_SUBCOMMAND.is_match(line) {
            continue;
        }
        let mut enum_idx = None;
        for k in idx..(idx + 6).min(lines.len()) {
            if RE_RS_ENUM.is_match(&lines[k]) {
                enum_idx = Some(k);
                break;
            }
        }
        let Some(enum_idx) = enum_idx else { continue };
        let end = brace_end(lines, enum_idx);
        let mut depth = 0i32;
        let mut members = Vec::new();
        for k in enum_idx..end {
            if depth == 1 && k > enum_idx {
                if let Some(cap) = RE_RS_VARIANT.captures(&lines[k]) {
                    members.push(out.commands.len());
                    out.commands.push(CliCommand {
                        name: kebab(&cap[1]),
                        kind: CommandKind::Subcommand,
                        range: LineRange::new(idx + 1, end + 1),
                        parent: None,
                        aliases: Vec::new(),
                        parameters: Vec::new(),
                        framework: "clap-derive".to_string(),
                        evidence: Evidence::Observed,
                        name_source: NameSource::Derived,
                    });
                }
            }
            depth += lines[k].matches('{').count() as i32 - lines[k].matches('}').count() as i32;
        }
        if !members.is_empty() {
            out.groups.push(CliGroup {
                kind: GroupKind::CommandSection,
                range: LineRange::new(idx + 1, end + 1),
                flags: Vec::new(),
                commands: members,
            });
        }
    }
    out
}

// ---------------- JS/TS (commander / yargs) ----------------

static RE_JS_OPTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\.option\(\s*(?:"([^"]+)"|'([^']+)')"#).unwrap());
static RE_JS_COMMAND: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\.command\(\s*(?:"([^"]+)"|'([^']+)')"#).unwrap());
static RE_JS_COMMAND_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bcommand\s*:\s*(?:"([^"]+)"|'([^']+)')"#).unwrap());

fn detect_javascript(lines: &[String]) -> Out {
    let mut out = Out::new();
    let mut flag_matches: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut cmd_matches: Vec<(usize, Vec<usize>)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        for cap in RE_JS_OPTION.captures_iter(line) {
            let spec = quoted2(&cap);
            let mut long: Option<String> = None;
            let mut short: Option<String> = None;
            let mut value_name: Option<String> = None;
            for part in spec.split(',') {
                let part = part.trim();
                let mut words = part.split_whitespace();
                let Some(token) = words.next() else { continue };
                if let Some(v) = words.next() {
                    if (v.starts_with('<') && v.ends_with('>'))
                        || (v.starts_with('[') && v.ends_with(']'))
                    {
                        value_name = Some(v.to_string());
                    }
                }
                if token.starts_with("--") {
                    long = Some(token[2..].to_string());
                } else if token.starts_with('-') && token.len() == 2 {
                    short = Some(token[1..].to_string());
                } else if !token.starts_with('-') && token.len() > 1 {
                    // A bare word becomes a long flag in the prototype.
                    long = Some(token.to_string());
                }
            }
            if long.is_none() && short.is_none() {
                continue;
            }
            let display = match &long {
                Some(l) => format!("--{l}"),
                None => format!("-{}", short.clone().unwrap()),
            };
            let flag_idx = out.flags.len();
            out.flags.push(CliFlag {
                long,
                short,
                display,
                value_name,
                value_type: None,
                default: None,
                range: LineRange::new(idx + 1, idx + 1),
                command: None,
                framework: "commander/yargs".to_string(),
                evidence: Evidence::Observed,
                name_source: NameSource::Explicit,
            });
            flag_matches.push((idx + 1, vec![flag_idx]));
        }
        for cap in RE_JS_COMMAND.captures_iter(line) {
            let spec = quoted2(&cap);
            let name = first_word(&spec).to_string();
            if name.is_empty() {
                continue;
            }
            let cmd_idx = out.commands.len();
            let rest = spec[name.len()..].trim().to_string();
            let parameters = parse_use_parameters(&rest, idx + 1, Some(cmd_idx));
            out.commands.push(CliCommand {
                name,
                kind: CommandKind::Command,
                range: LineRange::new(idx + 1, idx + 1),
                parent: None,
                aliases: Vec::new(),
                parameters,
                framework: "commander/yargs".to_string(),
                evidence: Evidence::Observed,
                name_source: NameSource::Explicit,
            });
            cmd_matches.push((idx + 1, vec![cmd_idx]));
        }
        // yargs object form: .command({ command: 'name', ... }).
        if line.contains(".command({") {
            for k in idx..(idx + 6).min(lines.len()) {
                if let Some(cap) = RE_JS_COMMAND_KEY.captures(&lines[k]) {
                    let spec = quoted2(&cap);
                    let name = first_word(&spec).to_string();
                    if !name.is_empty() {
                        let cmd_idx = out.commands.len();
                        out.commands.push(CliCommand {
                            name,
                            kind: CommandKind::Command,
                            range: LineRange::new(k + 1, k + 1),
                            parent: None,
                            aliases: Vec::new(),
                            parameters: Vec::new(),
                            framework: "yargs".to_string(),
                            evidence: Evidence::Observed,
                            name_source: NameSource::Explicit,
                        });
                        cmd_matches.push((k + 1, vec![cmd_idx]));
                    }
                    break;
                }
            }
        }
    }
    out.gap_groups(GroupKind::FlagSection, &flag_matches, &[]);
    out.gap_groups(GroupKind::CommandSection, &[], &cmd_matches);
    out
}

// ---------------- Shell (case dispatch) ----------------

static RE_BASH_CASE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*case\s+(.+?)\s+in\b").unwrap());
static RE_BASH_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*([A-Za-z][A-Za-z0-9_-]+(?:\|[A-Za-z0-9_-]+)*)\)").unwrap());
static RE_BASH_ESAC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*esac\b").unwrap());
static RE_BASH_CASE_START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*case\b").unwrap());
static RE_BASH_SUBJECT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\$\{?1(?::[-=?+][^}]*)?\}?$").unwrap());

fn detect_shell(lines: &[String]) -> Out {
    let mut out = Out::new();
    let mut i = 0;
    while i < lines.len() {
        let Some(cap) = RE_BASH_CASE.captures(&lines[i]) else {
            i += 1;
            continue;
        };
        let subject = cap[1].trim().trim_matches('"').trim_matches('\'');
        let lowered = subject.to_lowercase();
        let is_positional = RE_BASH_SUBJECT.is_match(subject);
        let is_named = ["cmd", "command", "action", "subcommand", "arg"]
            .iter()
            .any(|k| lowered.contains(k));
        if !is_positional && !is_named {
            i += 1;
            continue;
        }
        let mut depth = 1i32;
        let mut j = i + 1;
        let mut members: Vec<usize> = Vec::new();
        while j < lines.len() {
            if RE_BASH_ESAC.is_match(&lines[j]) {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                j += 1;
                continue;
            }
            if RE_BASH_CASE_START.is_match(&lines[j]) {
                depth += 1;
                j += 1;
                continue;
            }
            if depth == 1 {
                if let Some(pat) = RE_BASH_PATTERN.captures(&lines[j]) {
                    let mut alternatives = pat[1].split('|');
                    let name = alternatives.next().unwrap_or("").to_string();
                    if !name.is_empty() && !members.iter().any(|&m| out.commands[m].name == name) {
                        members.push(out.commands.len());
                        out.commands.push(CliCommand {
                            name,
                            kind: CommandKind::Dispatch,
                            range: LineRange::new(i + 1, j + 1),
                            parent: None,
                            aliases: alternatives.map(|a| a.to_string()).collect(),
                            parameters: Vec::new(),
                            framework: "shell-case".to_string(),
                            evidence: Evidence::Heuristic,
                            name_source: NameSource::Explicit,
                        });
                    }
                }
            }
            j += 1;
        }
        let end = j.min(lines.len() - 1);
        if !members.is_empty() {
            for &m in &members {
                out.commands[m].range = LineRange::new(i + 1, end + 1);
            }
            out.groups.push(CliGroup {
                kind: GroupKind::CommandSection,
                range: LineRange::new(i + 1, end + 1),
                flags: Vec::new(),
                commands: members,
            });
        }
        i = end + 1;
    }
    out
}

// ------------------------------------------------------------------
// Entry point
// ------------------------------------------------------------------

/// Extract the declared CLI structure of one source.
///
/// See the module documentation for scope, the observed/heuristic
/// distinction, and coverage caveats.
pub fn extract_cli(input: SourceInput<'_>) -> CliExtraction {
    let language = resolve_cli_language(input);
    let Some(language) = language else {
        return CliExtraction {
            language: None,
            supported: false,
            commands: Vec::new(),
            flags: Vec::new(),
            parameters: Vec::new(),
            groups: Vec::new(),
            coverage_notes: vec![
                "language is outside Module D's scope (powershell, python, go, rust, javascript, typescript, shell)".to_string(),
            ],
        };
    };
    let lines = input.lines();
    let mut out = match language.as_str() {
        "powershell" => detect_powershell(&lines),
        "python" => detect_python(&lines),
        "go" => detect_go(&lines),
        "rust" => detect_rust(&lines),
        "javascript" | "typescript" => detect_javascript(&lines),
        "shell" => detect_shell(&lines),
        _ => Out::new(),
    };
    sort_and_remap(&mut out);
    CliExtraction {
        language: Some(language.clone()),
        supported: true,
        commands: out.commands,
        flags: out.flags,
        parameters: out.parameters,
        groups: out.groups,
        coverage_notes: coverage_notes(&language),
    }
}

fn resolve_cli_language(input: SourceInput<'_>) -> Option<String> {
    if let Some(lang) = input.language {
        let canonical = match lang.to_ascii_lowercase().as_str() {
            "python" | "py" | "python3" => Some("python"),
            "powershell" | "ps1" | "pwsh" => Some("powershell"),
            "rust" | "rs" => Some("rust"),
            "go" | "golang" => Some("go"),
            "javascript" | "js" | "node" => Some("javascript"),
            "typescript" | "ts" => Some("typescript"),
            "shell" | "bash" | "sh" => Some("shell"),
            _ => None,
        };
        if let Some(c) = canonical {
            return Some(c.to_string());
        }
    }
    let path = input.path?;
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let language = match ext.as_str() {
        "py" => "python",
        "ps1" | "psm1" | "psd1" => "powershell",
        "rs" => "rust",
        "go" => "go",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "mts" | "cts" | "tsx" => "typescript",
        "sh" | "bash" => "shell",
        _ => return None,
    };
    Some(language.to_string())
}

fn coverage_notes(language: &str) -> Vec<String> {
    let mut notes = vec![
        "static extraction only: dynamically registered commands or flags (loops, reflection, plugin systems) cannot be detected and cannot be ruled out".to_string(),
        "multi-line registration calls contribute only the flags and names written on the opening line".to_string(),
    ];
    let extra = match language {
        "powershell" => "switch labels are heuristic: a switch over a status value has the same shape as command dispatch",
        "python" => "argparse flags are associated with a subcommand only when the subparser is held in a plain variable; chained or attribute receivers stay program-level",
        "go" => "FlagSet variables are collected per file; a FlagSet built in another file or stored in a struct field is not tracked",
        "rust" => "clap builder flags record the Arg id as the long name; an explicit .long(...) elsewhere in the builder chain is not followed",
        "javascript" | "typescript" => "commander and yargs declarations share one detector; aliases declared with .alias(...) are not extracted",
        "shell" => "case dispatch is heuristic: only subjects that are positional parameters or command-named variables qualify, and glob patterns are skipped",
        _ => "",
    };
    if !extra.is_empty() {
        notes.push(extra.to_string());
    }
    notes
}

/// Sort flags/commands/groups into source order and remap every
/// index that refers to them.
fn sort_and_remap(out: &mut Out) {
    let flag_order: Vec<usize> = {
        let mut idx: Vec<usize> = (0..out.flags.len()).collect();
        idx.sort_by_key(|&i| (out.flags[i].range.start, out.flags[i].display.clone()));
        idx
    };
    let flag_map: Vec<usize> = {
        let mut map = vec![0; flag_order.len()];
        for (new, old) in flag_order.iter().enumerate() {
            map[*old] = new;
        }
        map
    };
    let command_order: Vec<usize> = {
        let mut idx: Vec<usize> = (0..out.commands.len()).collect();
        idx.sort_by_key(|&i| (out.commands[i].range.start, out.commands[i].name.clone()));
        idx
    };
    let command_map: Vec<usize> = {
        let mut map = vec![0; command_order.len()];
        for (new, old) in command_order.iter().enumerate() {
            map[*old] = new;
        }
        map
    };
    let flags: Vec<CliFlag> = flag_order
        .iter()
        .map(|&old| {
            let mut flag = out.flags[old].clone();
            if let Some(c) = flag.command {
                flag.command = Some(command_map[c]);
            }
            flag
        })
        .collect();
    let commands: Vec<CliCommand> = command_order
        .iter()
        .map(|&old| {
            let mut command = out.commands[old].clone();
            if let Some(p) = command.parent {
                command.parent = Some(command_map[p]);
            }
            for param in command.parameters.iter_mut() {
                if let Some(c) = param.command {
                    param.command = Some(command_map[c]);
                }
            }
            command
        })
        .collect();
    for param in out.parameters.iter_mut() {
        if let Some(c) = param.command {
            param.command = Some(command_map[c]);
        }
    }
    for group in out.groups.iter_mut() {
        group.flags.iter_mut().for_each(|i| *i = flag_map[*i]);
        group.commands.iter_mut().for_each(|i| *i = command_map[*i]);
        group.flags.sort_unstable();
        group.commands.sort_unstable();
    }
    out.flags = flags;
    out.commands = commands;
    out.groups.sort_by_key(|g| (g.range.start, g.range.end));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract(content: &str, language: &str) -> CliExtraction {
        extract_cli(SourceInput::new(content).with_language(language))
    }

    #[test]
    fn argparse_flags_commands_and_association() {
        let src = "import argparse\n\
                   parser = argparse.ArgumentParser()\n\
                   parser.add_argument('--verbose', action='store_true')\n\
                   sub = parser.add_subparsers()\n\
                   build = sub.add_parser('build')\n\
                   build.add_argument('--target', type=str, default='all')\n\
                   build.add_argument('output')\n";
        let out = extract(src, "python");
        assert_eq!(out.commands.len(), 1);
        assert_eq!(out.commands[0].name, "build");
        assert_eq!(out.commands[0].kind, CommandKind::Subcommand);
        assert_eq!(out.flags.len(), 2);
        let target = out
            .flags
            .iter()
            .find(|f| f.long.as_deref() == Some("target"))
            .unwrap();
        assert_eq!(target.command, Some(0));
        assert_eq!(target.value_type.as_deref(), Some("str"));
        assert_eq!(target.default.as_deref(), Some("'all'"));
        let verbose = out
            .flags
            .iter()
            .find(|f| f.long.as_deref() == Some("verbose"))
            .unwrap();
        assert_eq!(verbose.command, None);
        assert_eq!(out.commands[0].parameters.len(), 1);
        assert_eq!(out.commands[0].parameters[0].name, "output");
    }

    #[test]
    fn powershell_param_types_and_switch_dispatch() {
        let src = "param(\n    [string]$Path = 'x',\n    [switch]$Force\n)\n\
                   switch ($cmd) {\n    'run' { }\n    'hide' { }\n    default { }\n}\n";
        let out = extract(src, "powershell");
        assert_eq!(out.flags.len(), 2);
        assert_eq!(out.flags[0].value_type.as_deref(), Some("string"));
        assert_eq!(out.flags[0].default.as_deref(), Some("'x'"));
        assert_eq!(out.commands.len(), 2);
        assert!(out
            .commands
            .iter()
            .all(|c| c.evidence == Evidence::Heuristic));
    }

    #[test]
    fn clap_derive_names_types_and_defaults() {
        let src = "#[derive(Parser)]\nstruct Cli {\n    #[arg(long, short)]\n    output_file: String,\n    #[arg(long = \"lvl\", default_value = \"3\")]\n    level: u8,\n}\n";
        let out = extract(src, "rust");
        assert_eq!(out.flags.len(), 2);
        let output = &out.flags[0];
        assert_eq!(output.long.as_deref(), Some("output-file"));
        assert_eq!(output.name_source, NameSource::Derived);
        assert_eq!(output.short.as_deref(), Some("o"));
        assert_eq!(output.value_type.as_deref(), Some("String"));
        let level = &out.flags[1];
        assert_eq!(level.long.as_deref(), Some("lvl"));
        assert_eq!(level.name_source, NameSource::Explicit);
        assert_eq!(level.default.as_deref(), Some("\"3\""));
    }

    #[test]
    fn shell_case_aliases_and_evidence() {
        let src = "#!/bin/sh\ncase \"$1\" in\n  install|i) ;;\n  remove) ;;\nesac\n";
        let out = extract(src, "shell");
        assert_eq!(out.commands.len(), 2);
        assert_eq!(out.commands[0].name, "install");
        assert_eq!(out.commands[0].aliases, vec!["i".to_string()]);
        assert!(out
            .commands
            .iter()
            .all(|c| c.evidence == Evidence::Heuristic));
    }

    #[test]
    fn unsupported_language_is_reported() {
        let out = extract("whatever", "cobol");
        assert!(!out.supported);
        assert!(!out.coverage_notes.is_empty());
    }
}

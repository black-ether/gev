//! Pure command reflow and colour rendering for the embedded live display.
//!
//! The renderer is a scanning aid, not a shell parser: it splits top-level
//! command connectors, keeps quoted strings and heredoc bodies intact, wraps
//! to the terminal width, and applies approximate token colours. Plain mode
//! produces the exact same text with no ANSI escapes.

use unicode_width::UnicodeWidthChar;

use super::live::{clip_dynamic, Style};

const RESET: &str = "\x1b[0m";
const PINK: &str = "\x1b[95m";
const LIGHT_BLUE: &str = "\x1b[96m";
const PATH_GRAY: &str = "\x1b[37m";
const VARIABLE_GREEN: &str = "\x1b[32m";
const QUOTE_WHITE: &str = "\x1b[97m";
const OPERATOR_GREEN: &str = "\x1b[92m";
const HEREDOC_GRAY: &str = "\x1b[90m";
const MARK_GREEN: &str = "\x1b[32m";
const MARK_RED: &str = "\x1b[31m";

const KNOWN_EXTENSIONS: &[&str] = &[
    "rs", "toml", "lock", "md", "txt", "json", "jsonl", "js", "ts", "tsx", "jsx", "py", "sh",
    "bash", "zsh", "ps1", "bat", "cmd", "yaml", "yml", "csv", "xml", "html", "css", "scss", "c",
    "h", "cc", "cpp", "hpp", "go", "java", "kt", "rb", "php", "sql", "env", "log", "ini", "cfg",
    "conf", "exe", "dll", "so", "dylib", "png", "jpg", "jpeg", "gif", "svg", "pdf", "zip",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Command,
    Flag,
    Path,
    Variable,
    Quote,
    Operator,
    Default,
    HeredocBody,
    HeredocDelimiter,
    MarkOk,
    MarkFail,
}

impl Kind {
    fn color(self) -> Option<&'static str> {
        match self {
            Kind::Command => Some(PINK),
            Kind::Flag => Some(LIGHT_BLUE),
            Kind::Path => Some(PATH_GRAY),
            Kind::Variable => Some(VARIABLE_GREEN),
            Kind::Quote => Some(QUOTE_WHITE),
            Kind::Operator => Some(OPERATOR_GREEN),
            Kind::HeredocBody | Kind::HeredocDelimiter => Some(HEREDOC_GRAY),
            Kind::MarkOk => Some(MARK_GREEN),
            Kind::MarkFail => Some(MARK_RED),
            Kind::Default => None,
        }
    }
}

#[derive(Clone, Debug)]
struct Segment {
    text: String,
    kind: Kind,
    space_before: bool,
}

#[derive(Clone, Debug)]
struct Block {
    prefix: &'static str,
    continuation: &'static str,
    prefix_kind: Kind,
    segments: Vec<Segment>,
}

#[derive(Clone, Debug)]
struct HeredocSpec {
    delimiter: String,
    strip_tabs: bool,
}

fn decode_display_escapes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '\\'
            && index + 2 < chars.len()
            && chars[index + 1] == 'u'
            && chars[index + 2] == '{'
        {
            let mut end = index + 3;
            while end < chars.len() && chars[end] != '}' {
                end += 1;
            }
            if end < chars.len() {
                let hex: String = chars[index + 3..end].iter().collect();
                if let Ok(code) = u32::from_str_radix(&hex, 16) {
                    if let Some(ch) = char::from_u32(code) {
                        if matches!(ch, '\n' | '\r' | '\t') {
                            out.push(ch);
                            index = end + 1;
                            continue;
                        }
                    }
                }
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn sanitize_command(input: &str) -> String {
    let decoded = decode_display_escapes(input);
    let normalized = decoded.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    for ch in normalized.chars() {
        match ch {
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            c if c.is_control()
                || matches!(
                    c,
                    '\u{061c}'
                        | '\u{200b}'..='\u{200f}'
                        | '\u{2028}'..='\u{202e}'
                        | '\u{2060}'..='\u{206f}'
                        | '\u{feff}'
                ) =>
            {
                out.push_str(&format!("\\u{{{:x}}}", c as u32))
            }
            c => out.push(c),
        }
    }
    out
}

fn read_word(chars: &[char], mut index: usize) -> (String, usize) {
    let start = index;
    let mut raw = String::new();
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\n' || ch == ' ' || ch == '\t' {
            break;
        }
        if ch == '&' || ch == '|' || ch == ';' || ch == '>' || ch == '<' {
            break;
        }
        if ch == '\'' {
            raw.push(ch);
            index += 1;
            while index < chars.len() {
                let inner = chars[index];
                raw.push(inner);
                index += 1;
                if inner == '\'' {
                    break;
                }
            }
            continue;
        }
        if ch == '"' {
            raw.push(ch);
            index += 1;
            while index < chars.len() {
                let inner = chars[index];
                raw.push(inner);
                index += 1;
                if inner == '\\' && index < chars.len() {
                    raw.push(chars[index]);
                    index += 1;
                    continue;
                }
                if inner == '"' {
                    break;
                }
            }
            continue;
        }
        if ch == '\\' && index + 1 < chars.len() {
            raw.push(ch);
            raw.push(chars[index + 1]);
            index += 2;
            continue;
        }
        raw.push(ch);
        index += 1;
    }
    (raw, index - start)
}

fn unquote(token: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = token.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '\'' => {
                index += 1;
                while index < chars.len() && chars[index] != '\'' {
                    out.push(chars[index]);
                    index += 1;
                }
                if index < chars.len() {
                    index += 1;
                }
            }
            '"' => {
                index += 1;
                while index < chars.len() && chars[index] != '"' {
                    if chars[index] == '\\' && index + 1 < chars.len() {
                        index += 1;
                    }
                    out.push(chars[index]);
                    index += 1;
                }
                if index < chars.len() {
                    index += 1;
                }
            }
            '\\' if index + 1 < chars.len() => {
                index += 1;
                out.push(chars[index]);
                index += 1;
            }
            ch => {
                out.push(ch);
                index += 1;
            }
        }
    }
    out
}

fn is_fully_quoted(token: &str) -> bool {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() < 2 || !matches!(chars[0], '\'' | '"') {
        return false;
    }
    let quote = chars[0];
    let mut index = 1;
    while index < chars.len() {
        let ch = chars[index];
        if quote == '"' && ch == '\\' && index + 1 < chars.len() {
            index += 2;
            continue;
        }
        if ch == quote {
            return index == chars.len() - 1;
        }
        index += 1;
    }
    false
}

fn looks_like_variable(token: &str) -> bool {
    if token.len() < 2 {
        return false;
    }
    if let Some(rest) = token.strip_prefix('$') {
        if rest.starts_with('{') && rest.ends_with('}') && rest.len() > 2 {
            return true;
        }
        if rest.len() >= 5
            && rest
                .get(..4)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("env:"))
        {
            return true;
        }
        return rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    if token.len() > 2 && token.starts_with('%') && token.ends_with('%') {
        let inner = &token[1..token.len() - 1];
        return !inner.is_empty()
            && inner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '(' || c == ')');
    }
    false
}

fn looks_like_path(token: &str) -> bool {
    if token.contains('/') || token.contains('\\') {
        return true;
    }
    let name = token.rsplit('\\').next().unwrap_or(token);
    if let Some((_, ext)) = name.rsplit_once('.') {
        if !ext.is_empty() {
            return KNOWN_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(ext));
        }
    }
    false
}

fn classify_word(token: &str, first_in_command: bool) -> Kind {
    if is_fully_quoted(token) {
        return Kind::Quote;
    }
    if first_in_command {
        return Kind::Command;
    }
    if token.len() > 1 && token.starts_with('-') {
        return Kind::Flag;
    }
    if looks_like_variable(token) {
        return Kind::Variable;
    }
    if looks_like_path(token) {
        return Kind::Path;
    }
    Kind::Default
}

fn push_segment(segments: &mut Vec<Segment>, text: String, kind: Kind, join: bool) {
    if text.is_empty() {
        return;
    }
    segments.push(Segment {
        text,
        kind,
        space_before: join && !segments.is_empty(),
    });
}

fn flush_command(
    blocks: &mut Vec<Block>,
    segments: &mut Vec<Segment>,
    first_in_command: &mut bool,
) {
    if segments.is_empty() {
        return;
    }
    let prefix = if blocks.is_empty() { "$ " } else { "  " };
    blocks.push(Block {
        prefix,
        continuation: "  ",
        prefix_kind: Kind::Default,
        segments: std::mem::take(segments),
    });
    *first_in_command = true;
}

fn consume_heredoc(chars: &[char], index: &mut usize, spec: &HeredocSpec, blocks: &mut Vec<Block>) {
    while *index < chars.len() {
        let start = *index;
        while *index < chars.len() && chars[*index] != '\n' {
            *index += 1;
        }
        let line: String = chars[start..*index].iter().collect();
        if *index < chars.len() && chars[*index] == '\n' {
            *index += 1;
        }
        let line = line.strip_suffix('\r').unwrap_or(&line);
        let candidate = if spec.strip_tabs {
            line.trim_start_matches([' ', '\t'])
        } else {
            line
        };
        if candidate == spec.delimiter {
            blocks.push(Block {
                prefix: "  ",
                continuation: "  ",
                prefix_kind: Kind::HeredocDelimiter,
                segments: vec![Segment {
                    text: candidate.to_string(),
                    kind: Kind::HeredocDelimiter,
                    space_before: false,
                }],
            });
            return;
        }
        blocks.push(Block {
            prefix: "    ",
            continuation: "    ",
            prefix_kind: Kind::HeredocBody,
            segments: vec![Segment {
                text: line.to_string(),
                kind: Kind::HeredocBody,
                space_before: false,
            }],
        });
    }
}

fn parse_blocks(command: &str) -> Vec<Block> {
    let sanitized = sanitize_command(command);
    let chars: Vec<char> = sanitized.chars().collect();
    let mut blocks = Vec::new();
    let mut current: Vec<Segment> = Vec::new();
    let mut first_in_command = true;
    let mut pending: Vec<HeredocSpec> = Vec::new();
    let mut index = 0;

    while index < chars.len() {
        while index < chars.len() && (chars[index] == ' ' || chars[index] == '\t') {
            index += 1;
        }
        if index >= chars.len() {
            break;
        }
        if chars[index] == '\n' {
            index += 1;
            flush_command(&mut blocks, &mut current, &mut first_in_command);
            if !pending.is_empty() {
                for spec in pending.drain(..) {
                    consume_heredoc(&chars, &mut index, &spec, &mut blocks);
                }
            }
            continue;
        }
        if chars[index] == '&' && index + 1 < chars.len() && chars[index + 1] == '&' {
            push_segment(&mut current, "&&".to_string(), Kind::Operator, true);
            index += 2;
            flush_command(&mut blocks, &mut current, &mut first_in_command);
            continue;
        }
        if chars[index] == '|' && index + 1 < chars.len() && chars[index + 1] == '|' {
            push_segment(&mut current, "||".to_string(), Kind::Operator, true);
            index += 2;
            flush_command(&mut blocks, &mut current, &mut first_in_command);
            continue;
        }
        if chars[index] == '|' {
            push_segment(&mut current, "|".to_string(), Kind::Operator, true);
            index += 1;
            flush_command(&mut blocks, &mut current, &mut first_in_command);
            continue;
        }
        if chars[index] == ';' {
            push_segment(&mut current, ";".to_string(), Kind::Operator, false);
            index += 1;
            flush_command(&mut blocks, &mut current, &mut first_in_command);
            continue;
        }
        if chars[index] == '<' && index + 1 < chars.len() && chars[index + 1] == '<' {
            let strip_tabs = index + 2 < chars.len() && chars[index + 2] == '-';
            let op = if strip_tabs { "<<-" } else { "<<" };
            index += op.len();
            push_segment(&mut current, op.to_string(), Kind::Operator, true);
            let spaces_start = index;
            while index < chars.len() && (chars[index] == ' ' || chars[index] == '\t') {
                index += 1;
            }
            let had_space = index > spaces_start;
            if index < chars.len() && chars[index] != '\n' {
                let (raw, used) = read_word(&chars, index);
                if used > 0 {
                    index += used;
                    let delimiter = unquote(&raw);
                    let kind = if is_fully_quoted(&raw) {
                        Kind::Quote
                    } else {
                        Kind::Default
                    };
                    push_segment(&mut current, raw, kind, had_space);
                    if !delimiter.is_empty() {
                        pending.push(HeredocSpec {
                            delimiter,
                            strip_tabs,
                        });
                    }
                }
            }
            continue;
        }
        if chars[index] == '>' {
            let op = if index + 1 < chars.len() && chars[index + 1] == '>' {
                ">>"
            } else {
                ">"
            };
            push_segment(&mut current, op.to_string(), Kind::Operator, true);
            index += op.len();
            continue;
        }
        if chars[index] == '<' {
            push_segment(&mut current, "<".to_string(), Kind::Operator, true);
            index += 1;
            continue;
        }
        let (raw, used) = read_word(&chars, index);
        if used == 0 {
            let ch = chars[index];
            push_segment(&mut current, ch.to_string(), Kind::Default, true);
            index += 1;
            continue;
        }
        let kind = classify_word(&raw, first_in_command);
        push_segment(&mut current, raw, kind, true);
        first_in_command = false;
        index += used;
    }
    flush_command(&mut blocks, &mut current, &mut first_in_command);
    if blocks.is_empty() {
        blocks.push(Block {
            prefix: "$ ",
            continuation: "  ",
            prefix_kind: Kind::Default,
            segments: Vec::new(),
        });
    }
    blocks
}

fn char_width(ch: char) -> usize {
    UnicodeWidthChar::width(ch).unwrap_or(0)
}

fn text_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

fn split_at_width(text: &str, max: usize) -> (&str, &str) {
    let max = max.max(1);
    let mut width = 0;
    let mut end = 0;
    for (index, ch) in text.char_indices() {
        let w = char_width(ch);
        if width + w > max {
            if index == 0 {
                end = ch.len_utf8();
            }
            break;
        }
        width += w;
        end = index + ch.len_utf8();
    }
    text.split_at(end)
}

struct LayoutState {
    current: Vec<Segment>,
    current_width: usize,
}

fn flush_layout(lines: &mut Vec<Vec<Segment>>, state: &mut LayoutState, continuation_width: usize) {
    lines.push(std::mem::take(&mut state.current));
    state.current_width = continuation_width;
}

#[allow(clippy::too_many_arguments)]
fn place_part(
    part: &str,
    kind: Kind,
    space_before: bool,
    width: usize,
    prefix_width: usize,
    continuation_width: usize,
    state: &mut LayoutState,
    lines: &mut Vec<Vec<Segment>>,
) {
    let _ = prefix_width;
    let mut rest = part;
    let mut allow_space = space_before;
    while !rest.is_empty() {
        let space_w = usize::from(allow_space && !state.current.is_empty());
        let available = width.saturating_sub(state.current_width + space_w);
        let rest_width = text_width(rest);
        if rest_width <= available {
            if space_w > 0 {
                state.current.push(Segment {
                    text: " ".to_string(),
                    kind: Kind::Default,
                    space_before: false,
                });
                state.current_width += 1;
            }
            state.current.push(Segment {
                text: rest.to_string(),
                kind,
                space_before: false,
            });
            state.current_width += rest_width;
            return;
        }
        if !state.current.is_empty() {
            let fresh_available = width.saturating_sub(continuation_width);
            if rest_width <= fresh_available {
                flush_layout(lines, state, continuation_width);
                allow_space = false;
                continue;
            }
            if available > 0 {
                let (chunk, remainder) = split_at_width(rest, available);
                if !chunk.is_empty() {
                    if space_w > 0 {
                        state.current.push(Segment {
                            text: " ".to_string(),
                            kind: Kind::Default,
                            space_before: false,
                        });
                        state.current_width += 1;
                    }
                    state.current.push(Segment {
                        text: chunk.to_string(),
                        kind,
                        space_before: false,
                    });
                    rest = remainder;
                    allow_space = false;
                    flush_layout(lines, state, continuation_width);
                    continue;
                }
            }
            flush_layout(lines, state, continuation_width);
            allow_space = false;
            continue;
        }
        let available = width.saturating_sub(state.current_width).max(1);
        let (chunk, remainder) = split_at_width(rest, available);
        state.current.push(Segment {
            text: chunk.to_string(),
            kind,
            space_before: false,
        });
        state.current_width += text_width(chunk);
        rest = remainder;
        allow_space = false;
        if !rest.is_empty() {
            flush_layout(lines, state, continuation_width);
        }
    }
}

fn layout_block(block: &Block, width: usize) -> Vec<(String, Vec<Segment>)> {
    let width = width.max(1);
    let prefix_width = text_width(block.prefix);
    let continuation_width = text_width(block.continuation);
    let mut lines: Vec<Vec<Segment>> = Vec::new();
    let mut state = LayoutState {
        current: Vec::new(),
        current_width: prefix_width,
    };
    for segment in &block.segments {
        if segment.text.is_empty() {
            lines.push(Vec::new());
            continue;
        }
        let parts = segment.text.split('\n');
        let mut first_part = true;
        for part in parts {
            if !first_part {
                flush_layout(&mut lines, &mut state, continuation_width);
            }
            let space_before = segment.space_before && first_part;
            if !part.is_empty() {
                place_part(
                    part,
                    segment.kind,
                    space_before,
                    width,
                    prefix_width,
                    continuation_width,
                    &mut state,
                    &mut lines,
                );
            }
            first_part = false;
        }
    }
    if !state.current.is_empty() || lines.is_empty() {
        lines.push(std::mem::take(&mut state.current));
    }
    lines
        .into_iter()
        .enumerate()
        .map(|(index, segments)| {
            let prefix = if index == 0 {
                block.prefix
            } else {
                block.continuation
            };
            (prefix.to_string(), segments)
        })
        .collect()
}

fn render_line(prefix: &str, prefix_kind: Kind, segments: &[Segment], style: Style) -> String {
    if style == Style::Plain {
        let mut out = String::from(prefix);
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 && segment.space_before && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(&segment.text);
        }
        return out;
    }
    let mut groups: Vec<(Option<&'static str>, String)> = Vec::new();
    let mut push_group = |color: Option<&'static str>, text: &str| {
        if text.is_empty() {
            return;
        }
        if let Some((last_color, last_text)) = groups.last_mut() {
            if *last_color == color {
                last_text.push_str(text);
                return;
            }
        }
        groups.push((color, text.to_string()));
    };
    push_group(prefix_kind.color(), prefix);
    for segment in segments {
        push_group(segment.kind.color(), &segment.text);
    }
    let mut out = String::new();
    for (color, text) in groups {
        if let Some(color) = color {
            out.push_str(color);
            out.push_str(&text);
            out.push_str(RESET);
        } else {
            out.push_str(&text);
        }
    }
    if !out.ends_with(RESET) {
        out.push_str(RESET);
    }
    out
}

fn render_blocks(blocks: &[Block], width: usize, style: Style) -> Vec<String> {
    let mut out = Vec::new();
    for block in blocks {
        for (prefix, segments) in layout_block(block, width) {
            out.push(render_line(&prefix, block.prefix_kind, &segments, style));
        }
    }
    out
}

fn append_suffix(blocks: &mut Vec<Block>, suffix: Vec<Segment>) {
    if blocks.is_empty() {
        blocks.push(Block {
            prefix: "$ ",
            continuation: "  ",
            prefix_kind: Kind::Default,
            segments: Vec::new(),
        });
    }
    let last = blocks.last_mut().expect("non-empty");
    let mut add_space = !last.segments.is_empty();
    for mut segment in suffix {
        segment.space_before = add_space || segment.space_before;
        add_space = true;
        last.segments.push(segment);
    }
}

/// Reflow a command into complete display lines, with approximate token
/// colouring in ANSI style and zero escapes in plain style.
pub(crate) fn render_command(command: &str, width: usize, style: Style) -> Vec<String> {
    render_blocks(&parse_blocks(command), width, style)
}

/// Running display: commands that reflow to at most three lines show fully
/// with the elapsed timer on the last line; longer ones show the first
/// sub-command line, an ellipsis and the timer until they settle.
pub(crate) fn render_running(
    command: &str,
    width: usize,
    style: Style,
    seconds: f64,
) -> Vec<String> {
    let base_lines = render_command(command, width, style);
    if base_lines.len() <= 3 {
        let mut blocks = parse_blocks(command);
        append_suffix(
            &mut blocks,
            vec![Segment {
                text: format!("· {:.1}s", seconds),
                kind: Kind::Default,
                space_before: true,
            }],
        );
        return render_blocks(&blocks, width, style);
    }
    let first = base_lines.first().cloned().unwrap_or_default();
    let prefix = if style == Style::Ansi {
        first.strip_suffix(RESET).unwrap_or(&first)
    } else {
        &first
    };
    let suffix = match style {
        Style::Plain => format!(" … · {:.1}s", seconds),
        Style::Ansi => format!("{RESET} … · {:.1}s{RESET}", seconds),
    };
    vec![clip_dynamic(prefix, &suffix, width)]
}

/// Full running rendering for committed (non-dynamic) lines.
pub(crate) fn render_running_full(
    command: &str,
    width: usize,
    style: Style,
    seconds: f64,
) -> Vec<String> {
    let mut blocks = parse_blocks(command);
    append_suffix(
        &mut blocks,
        vec![Segment {
            text: format!("· {:.1}s", seconds),
            kind: Kind::Default,
            space_before: true,
        }],
    );
    render_blocks(&blocks, width, style)
}

/// Settled rendering: complete reflow plus `✓`/`✗ · Ns` on the last line.
pub(crate) fn render_settled(
    command: &str,
    width: usize,
    style: Style,
    ok: bool,
    duration_ms: u64,
) -> Vec<String> {
    let mut blocks = parse_blocks(command);
    let seconds = duration_ms as f64 / 1000.0;
    append_suffix(
        &mut blocks,
        vec![
            Segment {
                text: if ok { "✓" } else { "✗" }.to_string(),
                kind: if ok { Kind::MarkOk } else { Kind::MarkFail },
                space_before: true,
            },
            Segment {
                text: format!("· {:.1}s", seconds),
                kind: Kind::Default,
                space_before: true,
            },
        ],
    );
    render_blocks(&blocks, width, style)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(command: &str, width: usize) -> Vec<String> {
        render_command(command, width, Style::Plain)
    }

    #[test]
    fn splits_top_level_operators_and_keeps_operators_visible() {
        assert_eq!(
            plain("echo a && echo b || echo c; echo d | grep e", 80),
            vec![
                "$ echo a &&",
                "  echo b ||",
                "  echo c;",
                "  echo d |",
                "  grep e",
            ]
        );
    }

    #[test]
    fn quotes_and_heredoc_bodies_never_split_on_operators() {
        assert_eq!(
            plain("echo \"a && b\" 'c || d'", 80),
            vec!["$ echo \"a && b\" 'c || d'"]
        );
        assert_eq!(
            plain("cat <<'EOF'\nfoo && bar | baz\nEOF\n", 80),
            vec!["$ cat <<'EOF'", "    foo && bar | baz", "  EOF"]
        );
    }

    #[test]
    fn classifies_tokens_with_the_required_palette_and_resets_lines() {
        let lines = render_command(
            "cargo test --lib src/lib.rs $HOME ${DIR} %TEMP% $env:PATH \"hello world\" > out.txt",
            120,
            Style::Ansi,
        );
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert!(line.contains(&format!("{PINK}cargo{RESET}")), "{line}");
        assert!(
            line.contains(&format!("{LIGHT_BLUE}--lib{RESET}")),
            "{line}"
        );
        assert!(
            line.contains(&format!("{PATH_GRAY}src/lib.rs{RESET}")),
            "{line}"
        );
        assert!(
            line.contains(&format!("{PATH_GRAY}out.txt{RESET}")),
            "{line}"
        );
        assert!(
            line.contains(&format!("{VARIABLE_GREEN}$HOME{RESET}")),
            "{line}"
        );
        assert!(
            line.contains(&format!("{VARIABLE_GREEN}${{DIR}}{RESET}")),
            "{line}"
        );
        assert!(
            line.contains(&format!("{VARIABLE_GREEN}%TEMP%{RESET}")),
            "{line}"
        );
        assert!(
            line.contains(&format!("{VARIABLE_GREEN}$env:PATH{RESET}")),
            "{line}"
        );
        assert!(
            line.contains(&format!("{QUOTE_WHITE}\"hello world\"{RESET}")),
            "{line}"
        );
        assert!(
            line.contains(&format!("{OPERATOR_GREEN}>{RESET}")),
            "{line}"
        );
        assert!(line.ends_with(RESET), "{line}");
    }

    #[test]
    fn plain_style_is_identical_text_without_ansi() {
        let command = "python - <<'PY'\nprint(\"hi\")\nPY";
        let styled = render_command(command, 80, Style::Ansi);
        let plain_lines = render_command(command, 80, Style::Plain);
        let stripped: Vec<String> = styled.iter().map(|line| strip_ansi(line)).collect();
        assert_eq!(stripped, plain_lines);
        assert!(plain_lines.iter().all(|line| !line.contains('\x1b')));
        assert_eq!(
            plain_lines,
            vec!["$ python - <<'PY'", "    print(\"hi\")", "  PY"]
        );
    }

    #[test]
    fn heredoc_forms_render_body_dark_gray_without_token_colouring() {
        for header in ["cat <<EOF", "cat <<'EOF'", "cat <<\"EOF\"", "cat <<-EOF"] {
            let command = format!("{header}\nBODY --flag $VAR\nEOF\necho done");
            let lines = render_command(&command, 80, Style::Ansi);
            assert_eq!(strip_ansi(&lines[0]), format!("$ {header}"));
            let body = lines.iter().find(|line| line.contains("BODY")).unwrap();
            assert_eq!(strip_ansi(body), "    BODY --flag $VAR");
            assert!(body.starts_with(HEREDOC_GRAY), "{body}");
            assert!(
                !body.contains(PINK)
                    && !body.contains(LIGHT_BLUE)
                    && !body.contains(VARIABLE_GREEN)
            );
            assert!(lines.iter().any(|line| strip_ansi(line) == "  EOF"));
            assert!(lines.iter().all(|line| !line.contains("\\u{a}")));
        }
    }

    #[test]
    fn wraps_long_lines_at_width_with_hanging_indent_and_keeps_content() {
        let command = format!("echo {}", "a".repeat(50));
        let lines = render_command(&command, 20, Style::Plain);
        assert!(lines.len() > 1);
        for line in &lines {
            assert!(text_width(line) <= 20, "{line:?}");
        }
        assert!(lines[0].starts_with("$ echo "));
        assert!(lines[1..].iter().all(|line| line.starts_with("  ")));
        let joined: String = lines
            .iter()
            .map(|line| line[2..].to_string())
            .collect::<Vec<_>>()
            .join("");
        assert_eq!(joined, format!("echo {}", "a".repeat(50)));
    }

    #[test]
    fn display_escape_decoding_keeps_non_whitespace_escapes_literal() {
        assert_eq!(
            plain("echo a\\u{a}echo b", 80),
            vec!["$ echo a", "  echo b"]
        );
        let escaped = plain("echo \\u{1b}[31msecret", 80);
        assert!(escaped[0].contains("\\u{1b}[31msecret"), "{escaped:?}");
        assert!(!escaped[0].contains('\x1b'));
        let raw = plain("echo \x1b[31mred", 80);
        assert!(raw[0].contains("\\u{1b}"), "{raw:?}");
        assert!(plain("echo [redacted]", 80)[0].contains("[redacted]"));
    }

    #[test]
    fn settled_suffix_lands_on_last_line_with_mark_semantics() {
        let ok = render_settled("echo a && echo b", 80, Style::Ansi, true, 1234);
        assert_eq!(ok.len(), 2);
        assert!(ok[0].ends_with(RESET));
        assert!(ok[1].contains(&format!("{MARK_GREEN}✓{RESET}")));
        assert!(ok[1].ends_with(&format!(" · 1.2s{RESET}")));
        let fail = render_settled("false", 80, Style::Plain, false, 500);
        assert_eq!(fail, vec!["$ false ✗ · 0.5s"]);
        assert!(render_settled("true", 80, Style::Ansi, false, 500)[0]
            .contains(&format!("{MARK_RED}✗{RESET}")));
    }

    #[test]
    fn running_shows_three_or_fewer_lines_fully_but_compacts_longer_ones() {
        let two = render_running("echo a && echo b", 80, Style::Plain, 0.2);
        assert_eq!(two, vec!["$ echo a &&", "  echo b · 0.2s"]);
        let three = render_running("echo a && echo b && echo c", 80, Style::Plain, 0.2);
        assert_eq!(three.len(), 3);
        assert!(three[2].ends_with(" · 0.2s"));

        let long = render_running(
            "echo a && echo b && echo c && echo d",
            80,
            Style::Plain,
            0.2,
        );
        assert_eq!(long, vec!["$ echo a && … · 0.2s"]);
        let settled = render_settled(
            "echo a && echo b && echo c && echo d",
            80,
            Style::Plain,
            true,
            200,
        );
        assert_eq!(settled.len(), 4);
        assert!(settled[3].ends_with(" ✓ · 0.2s"));
    }

    #[test]
    fn every_subcommand_gets_its_own_command_word_and_every_line_resets() {
        let lines = render_command("echo a && grep b", 80, Style::Ansi);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains(&format!("{PINK}echo{RESET}")));
        assert!(lines[1].contains(&format!("{PINK}grep{RESET}")));
        assert!(lines[0].contains(&format!("{OPERATOR_GREEN}&&{RESET}")));
        assert!(lines.iter().all(|line| line.ends_with(RESET)));
        assert!(strip_ansi(&lines[1]).starts_with("  grep"));
    }

    #[test]
    fn long_commands_and_heredocs_keep_all_content_when_settled() {
        let payload = "q".repeat(1500);
        let lines = render_command(&format!("echo {payload}"), 80, Style::Ansi);
        let joined: String = lines
            .iter()
            .map(|line| strip_ansi(line))
            .collect::<Vec<_>>()
            .join("");
        assert_eq!(joined.matches('q').count(), 1500);
        assert!(lines.iter().all(|line| !line.contains('…')));

        let heredoc_lines: String = (0..60)
            .map(|index| format!("line {index}\n"))
            .collect::<String>();
        let command = format!("cat <<'EOF'\n{heredoc_lines}EOF");
        let lines = render_command(&command, 80, Style::Plain);
        let rendered = lines.join("\n");
        for index in 0..60 {
            assert!(rendered.contains(&format!("    line {index}")), "{index}");
        }
        assert!(rendered.contains("\n  EOF"));
        assert!(!rendered.contains("\\u{a}"));
    }

    #[test]
    fn dashed_heredoc_strips_tab_indented_delimiter() {
        let command = "cat <<-EOF\n\tbody\n\tEOF\necho done";
        let lines = render_command(command, 80, Style::Plain);
        assert!(lines.iter().any(|line| line == "  EOF"), "{lines:?}");
        assert!(lines.iter().any(|line| line.contains("body")), "{lines:?}");
        assert_eq!(lines.last().unwrap(), "  echo done");
    }

    #[test]
    fn compact_running_line_clips_colour_to_width_with_timer() {
        let command = format!("echo {}", "w".repeat(200));
        let lines = render_running(&command, 40, Style::Ansi, 0.3);
        assert_eq!(lines.len(), 1);
        assert_eq!(visible_width(&lines[0]), 40);
        assert!(strip_ansi(&lines[0]).ends_with(" … · 0.3s"));
        assert!(lines[0].ends_with(RESET));
    }

    fn visible_width(text: &str) -> usize {
        let mut chars = text.chars().peekable();
        let mut width = 0;
        while let Some(ch) = chars.next() {
            if ch == '\x1b' {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
            } else {
                width += char_width(ch);
            }
        }
        width
    }

    fn strip_ansi(text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::new();
        let mut index = 0;
        while index < chars.len() {
            if chars[index] == '\x1b' {
                index += 1;
                if index < chars.len() && chars[index] == '[' {
                    index += 1;
                    while index < chars.len() {
                        let ch = chars[index];
                        index += 1;
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
            } else {
                out.push(chars[index]);
                index += 1;
            }
        }
        out
    }
}

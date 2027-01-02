//! Inline multiline line editor for the `--longer` / `session resume` prompt.
//!
//! The editing core — [`Buffer`], [`Action`], [`action_for_key`], [`apply`],
//! the display [`layout`] and the [`VtInput`] byte decoder — is pure and
//! unit-tested. The short driver at the bottom of the file is the only part
//! that touches the terminal. The editor is inline only: prompt and buffer are
//! drawn over stderr without an alternate screen, status bar, pinned input box
//! or mouse capture, so the submitted content flows into normal scrollback.
//! Raw mode, bracketed paste and (on Windows) VT input plus win32-input-mode
//! are armed only while a line is being read and are restored by a drop guard
//! on every exit path — submit, EOF, interrupt, read error and panic — leaving
//! turn output rendering untouched.
//!
//! On Unix the input comes from crossterm's event reader, whose parser already
//! reports `Event::Paste` for a bracketed paste. On Windows crossterm's reader
//! only consumes console key records and never sees the paste markers, so the
//! Windows path enables `ENABLE_VIRTUAL_TERMINAL_INPUT` and win32-input-mode
//! (`ESC[?9001h`) and decodes the raw console byte stream itself with
//! [`VtInput`]: legacy VT key sequences, win32-input-mode key records, UTF-8
//! text and `ESC[200~ … ESC[201~` bracketed paste.

// The Windows VT/win32-input decoder is compiled on every platform so its
// unit tests run everywhere; off Windows nothing but the tests uses it.
#![cfg_attr(not(any(windows, test)), allow(dead_code))]

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::cursor::{MoveDown, MoveToColumn, MoveUp};
use crossterm::event::{KeyCode, KeyModifiers};
use crossterm::queue;
use crossterm::terminal::{self, Clear, ClearType};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::chat::LineRead;

/// One editing command in the editor's own terms, translated from a key
/// event or a paste by [`action_for_key`]. Keeping this enum independent of
/// crossterm lets the key map be tested without a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Insert(char),
    InsertNewline,
    Paste(String),
    Backspace,
    Delete,
    MoveLeft,
    MoveRight,
    MoveUp,
    MoveDown,
    LineStart,
    LineEnd,
    WordLeft,
    WordRight,
    DeleteWordBefore,
    /// Ctrl+U: drop the whole buffer.
    Clear,
    /// Plain Enter: submit the whole buffer as one turn.
    Submit,
    /// Ctrl+C: clear a non-empty buffer, end the prompt on an empty one.
    Interrupt,
    /// Ctrl+D: end the prompt on an empty buffer.
    Eof,
}

/// Map a crossterm key (code + modifiers) to an [`Action`], or `None` for
/// keys the editor ignores (Tab completion, history recall, function keys and
/// unbound control chords are all deliberately out of scope).
pub(crate) fn action_for_key(code: KeyCode, modifiers: KeyModifiers) -> Option<Action> {
    let ctrl = modifiers.contains(KeyModifiers::CONTROL);
    let alt = modifiers.contains(KeyModifiers::ALT);
    let shift = modifiers.contains(KeyModifiers::SHIFT);
    match code {
        // Plain Enter submits; Shift+Enter inserts a newline where the
        // terminal reports the modifier distinctly, and Alt+Enter does so
        // everywhere. Ctrl+Enter is a newline too: conhost on Windows
        // reports a delivered LF (Ctrl+J, and the newline inside a bracketed
        // paste) as Enter with CONTROL, so without this a pasted newline
        // would submit the prompt.
        KeyCode::Enter => Some(if shift || alt || ctrl {
            Action::InsertNewline
        } else {
            Action::Submit
        }),
        // Ctrl+J is the portable newline chord (Unix terminals deliver it as
        // LF, never as Enter).
        KeyCode::Char('j') if ctrl => Some(Action::InsertNewline),
        KeyCode::Char('c') if ctrl => Some(Action::Interrupt),
        KeyCode::Char('d') if ctrl => Some(Action::Eof),
        KeyCode::Char('a') if ctrl => Some(Action::LineStart),
        KeyCode::Char('e') if ctrl => Some(Action::LineEnd),
        KeyCode::Char('u') if ctrl => Some(Action::Clear),
        KeyCode::Char('w') if ctrl => Some(Action::DeleteWordBefore),
        KeyCode::Char('b') if alt => Some(Action::WordLeft),
        KeyCode::Char('f') if alt => Some(Action::WordRight),
        KeyCode::Backspace => Some(Action::Backspace),
        KeyCode::Delete => Some(Action::Delete),
        KeyCode::Left => Some(Action::MoveLeft),
        KeyCode::Right => Some(Action::MoveRight),
        KeyCode::Up => Some(Action::MoveUp),
        KeyCode::Down => Some(Action::MoveDown),
        KeyCode::Home => Some(Action::LineStart),
        KeyCode::End => Some(Action::LineEnd),
        KeyCode::Char(c) if !ctrl && !alt => Some(Action::Insert(c)),
        _ => None,
    }
}

/// The multiline edit buffer: the text plus a cursor that is always on a
/// character boundary. All editing operations are pure string work with no
/// terminal involvement.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Buffer {
    text: String,
    cursor: usize,
}

fn prev_boundary(text: &str, index: usize) -> usize {
    let mut index = index - 1;
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn next_boundary(text: &str, index: usize) -> usize {
    let mut index = index + 1;
    while !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

/// Byte offset of the character `count` characters into `slice` (the slice
/// length when the line is shorter).
fn char_offset(slice: &str, count: usize) -> usize {
    slice
        .char_indices()
        .nth(count)
        .map(|(index, _)| index)
        .unwrap_or(slice.len())
}

fn word_left_index(text: &str, cursor: usize) -> usize {
    let mut index = cursor;
    while index > 0 {
        let prev = prev_boundary(text, index);
        if !text[prev..index]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
        {
            break;
        }
        index = prev;
    }
    while index > 0 {
        let prev = prev_boundary(text, index);
        if text[prev..index]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
        {
            break;
        }
        index = prev;
    }
    index
}

fn word_right_index(text: &str, cursor: usize) -> usize {
    let mut index = cursor;
    while index < text.len() {
        if !text[index..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
        {
            break;
        }
        index = next_boundary(text, index);
    }
    while index < text.len() {
        if text[index..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
        {
            break;
        }
        index = next_boundary(text, index);
    }
    index
}

impl Buffer {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn cursor(&self) -> usize {
        self.cursor
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub(crate) fn insert_char(&mut self, ch: char) {
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    pub(crate) fn insert_str(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    pub(crate) fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = prev_boundary(&self.text, self.cursor);
        self.text.replace_range(prev..self.cursor, "");
        self.cursor = prev;
    }

    pub(crate) fn delete(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        let next = next_boundary(&self.text, self.cursor);
        self.text.replace_range(self.cursor..next, "");
    }

    pub(crate) fn move_left(&mut self) {
        if self.cursor > 0 {
            self.cursor = prev_boundary(&self.text, self.cursor);
        }
    }

    pub(crate) fn move_right(&mut self) {
        if self.cursor < self.text.len() {
            self.cursor = next_boundary(&self.text, self.cursor);
        }
    }

    fn line_start_at(&self, index: usize) -> usize {
        self.text[..index]
            .rfind('\n')
            .map(|position| position + 1)
            .unwrap_or(0)
    }

    fn line_end_at(&self, index: usize) -> usize {
        self.text[index..]
            .find('\n')
            .map(|position| index + position)
            .unwrap_or(self.text.len())
    }

    pub(crate) fn move_line_start(&mut self) {
        self.cursor = self.line_start_at(self.cursor);
    }

    pub(crate) fn move_line_end(&mut self) {
        self.cursor = self.line_end_at(self.cursor);
    }

    pub(crate) fn move_up(&mut self) {
        let start = self.line_start_at(self.cursor);
        if start == 0 {
            return;
        }
        let column = self.text[start..self.cursor].chars().count();
        let previous_end = start - 1;
        let previous_start = self.line_start_at(previous_end);
        let line = &self.text[previous_start..previous_end];
        let column = column.min(line.chars().count());
        self.cursor = previous_start + char_offset(line, column);
    }

    pub(crate) fn move_down(&mut self) {
        let end = self.line_end_at(self.cursor);
        if end == self.text.len() {
            return;
        }
        let start = self.line_start_at(self.cursor);
        let column = self.text[start..self.cursor].chars().count();
        let next_start = end + 1;
        let next_end = self.line_end_at(next_start);
        let line = &self.text[next_start..next_end];
        let column = column.min(line.chars().count());
        self.cursor = next_start + char_offset(line, column);
    }

    pub(crate) fn word_left(&mut self) {
        self.cursor = word_left_index(&self.text, self.cursor);
    }

    pub(crate) fn word_right(&mut self) {
        self.cursor = word_right_index(&self.text, self.cursor);
    }

    pub(crate) fn delete_word_before(&mut self) {
        let start = word_left_index(&self.text, self.cursor);
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
    }

    pub(crate) fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }
}

/// Normalise pasted text: CRLF and bare CR become LF so the pasted newlines
/// are ordinary buffer newlines, and control characters other than newline
/// and tab are dropped (a paste must not smuggle terminal controls into the
/// prompt).
fn sanitize_paste(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\t' => out.push(ch),
            ch if !ch.is_control() => out.push(ch),
            _ => {}
        }
    }
    out
}

/// What one [`apply`] did to the editing session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// Still editing; redraw.
    Pending,
    /// The buffer is submitted exactly as it stands (the loop's own trim
    /// stays the only trimming).
    Submit(String),
    /// Prompt ended by Ctrl+C on an empty buffer.
    Interrupt,
    /// Prompt ended by Ctrl+D on an empty buffer.
    Eof,
}

/// Apply one action to the buffer and report whether editing continues.
pub(crate) fn apply(buffer: &mut Buffer, action: Action) -> Step {
    match action {
        Action::Insert(ch) => buffer.insert_char(ch),
        Action::InsertNewline => buffer.insert_char('\n'),
        Action::Paste(text) => buffer.insert_str(&sanitize_paste(&text)),
        Action::Backspace => buffer.backspace(),
        Action::Delete => buffer.delete(),
        Action::MoveLeft => buffer.move_left(),
        Action::MoveRight => buffer.move_right(),
        Action::MoveUp => buffer.move_up(),
        Action::MoveDown => buffer.move_down(),
        Action::LineStart => buffer.move_line_start(),
        Action::LineEnd => buffer.move_line_end(),
        Action::WordLeft => buffer.word_left(),
        Action::WordRight => buffer.word_right(),
        Action::DeleteWordBefore => buffer.delete_word_before(),
        Action::Clear => buffer.clear(),
        Action::Submit => return Step::Submit(buffer.text().to_string()),
        Action::Interrupt => {
            if buffer.is_empty() {
                return Step::Interrupt;
            }
            buffer.clear();
        }
        Action::Eof => {
            if buffer.is_empty() {
                return Step::Eof;
            }
        }
    }
    Step::Pending
}

/// One rendered frame of the editor: the visual rows from the prompt down,
/// each already wrapped at the terminal width, and the cursor's position in
/// rows/columns of that frame (0-based, display columns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Frame {
    pub(crate) rows: Vec<String>,
    pub(crate) cursor_row: usize,
    pub(crate) cursor_col: usize,
}

/// Display width of one character at `col`, expanding tabs to the next
/// 8-column stop so the computed columns match what the terminal prints.
fn char_width(ch: char, col: usize) -> usize {
    if ch == '\t' {
        8 - (col % 8)
    } else {
        UnicodeWidthChar::width(ch).unwrap_or(0)
    }
}

/// Lay the prompt and buffer out into visual rows at `width` columns,
/// wrapping lines ourselves (explicit row breaks, never terminal auto-wrap)
/// so wide characters and CJK measure exactly and the cursor can be placed
/// unambiguously. A cursor sitting exactly on a wrap boundary is reported at
/// column 0 of the following row, which is also added when it does not yet
/// exist.
pub(crate) fn layout(prompt: &str, buffer: &Buffer, width: usize) -> Frame {
    let width = width.max(1);
    let prompt_width = UnicodeWidthStr::width(prompt);
    let prefix = if prompt_width < width { prompt } else { "" };

    let mut rows: Vec<String> = Vec::new();
    let mut row = String::from(prefix);
    let mut col = UnicodeWidthStr::width(prefix);
    let mut row_index = 0usize;
    let mut byte = 0usize;
    let mut cursor_pos: Option<(usize, usize)> = None;
    let text = buffer.text();
    let cursor = buffer.cursor();

    for ch in text.chars() {
        if byte == cursor {
            cursor_pos = Some((row_index, col));
        }
        if ch == '\n' {
            rows.push(std::mem::take(&mut row));
            row_index += 1;
            col = 0;
            byte += 1;
            continue;
        }
        let mut advance = char_width(ch, col);
        if col + advance > width && col > 0 {
            rows.push(std::mem::take(&mut row));
            row_index += 1;
            col = 0;
            advance = char_width(ch, col);
        }
        if ch == '\t' {
            row.push_str(&" ".repeat(advance));
        } else {
            row.push(ch);
        }
        col += advance;
        byte += ch.len_utf8();
    }
    if byte == cursor {
        cursor_pos = Some((row_index, col));
    }
    rows.push(row);

    let (mut cursor_row, mut cursor_col) = cursor_pos.unwrap_or((row_index, col));
    if cursor_col >= width {
        cursor_row += 1;
        cursor_col = 0;
        while rows.len() <= cursor_row {
            rows.push(String::new());
        }
    }
    Frame {
        rows,
        cursor_row,
        cursor_col,
    }
}

/// The drawn region's anchor: the cursor row within the region from the top,
/// so the next redraw can return to the first row and clear downward.
struct Screen {
    cursor_row: u16,
    drawn: bool,
}

impl Screen {
    fn new() -> Self {
        Self {
            cursor_row: 0,
            drawn: false,
        }
    }

    fn draw(&mut self, out: &mut impl Write, prompt: &str, buffer: &Buffer) {
        let (width, height) = terminal::size().unwrap_or((80, 24));
        let width = (width as usize).max(1);
        let height = height.max(1);
        let frame = layout(prompt, buffer, width);

        if self.drawn {
            // The region top may have scrolled off a short terminal; never
            // ask for more rows up than the screen has.
            let up = self.cursor_row.min(height.saturating_sub(1));
            if up > 0 {
                let _ = queue!(out, MoveUp(up));
            }
            let _ = queue!(out, MoveToColumn(0), Clear(ClearType::FromCursorDown));
        }

        let mut text = String::new();
        for (index, row) in frame.rows.iter().enumerate() {
            if index > 0 {
                text.push_str("\r\n");
            }
            text.push_str(row);
        }
        let _ = out.write_all(text.as_bytes());

        let last_row = frame.rows.len().saturating_sub(1);
        let _ = queue!(out, MoveToColumn(0));
        if last_row > frame.cursor_row {
            let _ = queue!(out, MoveUp((last_row - frame.cursor_row) as u16));
        }
        let _ = queue!(out, MoveToColumn(frame.cursor_col as u16));
        let _ = out.flush();
        self.cursor_row = frame.cursor_row as u16;
        self.drawn = true;
    }

    /// Leave the drawn buffer in scrollback and start a fresh line for the
    /// next output.
    fn finish(&mut self, out: &mut impl Write, prompt: &str, buffer: &Buffer) {
        if self.drawn {
            let (width, _) = terminal::size().unwrap_or((80, 24));
            let frame = layout(prompt, buffer, (width as usize).max(1));
            let last_row = frame.rows.len().saturating_sub(1);
            let _ = queue!(out, MoveToColumn(0));
            if last_row > frame.cursor_row {
                let _ = queue!(out, MoveDown((last_row - frame.cursor_row) as u16));
            }
        }
        let _ = out.write_all(b"\r\n");
        let _ = out.flush();
        self.drawn = false;
        self.cursor_row = 0;
    }
}

/// One input item from the platform event source, in the editor's terms.
/// Both the Unix crossterm reader and the Windows VT/win32-input decoder
/// produce these, so the editing loop is platform-independent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InputEvent {
    Key(KeyCode, KeyModifiers),
    Paste(String),
    Resize,
}

/// Decoder for the raw console input byte stream on Windows: legacy VT key
/// sequences, win32-input-mode key records (`ESC[Vk;Sc;Uc;Kd;Cs;Rc_`), UTF-8
/// text and bracketed paste (`ESC[200~ … ESC[201~`). The Unix path uses
/// crossterm's own event parser instead, which already reports `Event::Paste`;
/// this decoder exists because crossterm's Windows reader only consumes key
/// records and never sees the paste markers. Pure byte work, so the grammar is
/// unit-tested without a terminal.
pub(crate) struct VtInput {
    pending: Vec<u8>,
    paste: Option<String>,
}

enum Scan {
    Advance(usize),
    Wait,
}

enum Escape {
    Wait,
    Done { next: usize, outcome: Outcome },
}

enum Outcome {
    None,
    Event(InputEvent),
    PasteStart,
    PasteEnd,
    Win32(Win32Key),
}

/// One win32-input-mode key record: virtual key, unicode character, control
/// key state bits, key down flag and repeat count (the scan code is ignored).
struct Win32Key {
    vk: u32,
    uc: u32,
    states: u32,
    down: bool,
    repeat: u32,
}

enum Utf8 {
    Wait,
    Invalid,
    Char(char, usize),
}

const VK_BACK: u32 = 0x08;
const VK_TAB: u32 = 0x09;
const VK_RETURN: u32 = 0x0d;
const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_MENU: u32 = 0x12;
const VK_ESCAPE: u32 = 0x1b;
const VK_PRIOR: u32 = 0x21;
const VK_NEXT: u32 = 0x22;
const VK_END: u32 = 0x23;
const VK_HOME: u32 = 0x24;
const VK_LEFT: u32 = 0x25;
const VK_UP: u32 = 0x26;
const VK_RIGHT: u32 = 0x27;
const VK_DOWN: u32 = 0x28;
const VK_INSERT: u32 = 0x2d;
const VK_DELETE: u32 = 0x2e;

/// Win32 control key state bits (wincon.h).
const RIGHT_ALT_PRESSED: u32 = 0x01;
const LEFT_ALT_PRESSED: u32 = 0x02;
const RIGHT_CTRL_PRESSED: u32 = 0x04;
const LEFT_CTRL_PRESSED: u32 = 0x08;
const SHIFT_PRESSED: u32 = 0x10;

impl VtInput {
    pub(crate) fn new() -> Self {
        Self {
            pending: Vec::new(),
            paste: None,
        }
    }

    /// Feed raw bytes from the console and collect every complete item. A
    /// trailing partial sequence stays buffered for the next call.
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Vec<InputEvent> {
        self.pending.extend_from_slice(bytes);
        let mut events = Vec::new();
        let mut index = 0;
        while index < self.pending.len() {
            let step = if self.paste.is_some() {
                self.paste_step(index, &mut events)
            } else {
                self.plain_step(index, &mut events)
            };
            match step {
                Scan::Advance(next) => index = next,
                Scan::Wait => break,
            }
        }
        if index > 0 {
            self.pending.drain(..index);
        }
        events
    }

    /// True when the only buffered byte is a lone ESC: the classic ambiguity
    /// between the Esc key and the first byte of an Alt chord.
    pub(crate) fn lone_escape(&self) -> bool {
        self.paste.is_none() && self.pending == [0x1b]
    }

    /// Resolve a buffered lone ESC as the Esc key once no more bytes arrive
    /// promptly.
    pub(crate) fn flush_escape(&mut self) -> Vec<InputEvent> {
        if self.lone_escape() {
            self.pending.clear();
            return vec![InputEvent::Key(KeyCode::Esc, KeyModifiers::NONE)];
        }
        Vec::new()
    }

    fn plain_step(&mut self, index: usize, events: &mut Vec<InputEvent>) -> Scan {
        let byte = self.pending[index];
        if byte == 0x1b {
            return match parse_escape(&self.pending, index) {
                Escape::Wait => Scan::Wait,
                Escape::Done { next, outcome } => {
                    match outcome {
                        Outcome::None | Outcome::PasteEnd => {}
                        Outcome::Event(event) => events.push(event),
                        Outcome::PasteStart => self.paste = Some(String::new()),
                        Outcome::Win32(key) => {
                            if key.down {
                                if let Some((code, modifiers)) = win32_key(&key) {
                                    for _ in 0..key.repeat.clamp(1, 64) {
                                        events.push(InputEvent::Key(code, modifiers));
                                    }
                                }
                            }
                        }
                    }
                    Scan::Advance(next)
                }
            };
        }
        if byte < 0x20 || byte == 0x7f {
            if let Some((code, modifiers)) = control_key(byte) {
                events.push(InputEvent::Key(code, modifiers));
            }
            return Scan::Advance(index + 1);
        }
        match decode_utf8(&self.pending, index) {
            Utf8::Wait => Scan::Wait,
            Utf8::Invalid => Scan::Advance(index + 1),
            Utf8::Char(ch, len) => {
                events.push(InputEvent::Key(KeyCode::Char(ch), KeyModifiers::NONE));
                Scan::Advance(index + len)
            }
        }
    }

    fn paste_step(&mut self, index: usize, events: &mut Vec<InputEvent>) -> Scan {
        let rest = &self.pending[index..];
        if rest[0] == 0x1b {
            // The end marker is checked before generic escape parsing.
            const END: &[u8] = b"\x1b[201~";
            if rest.len() < END.len() && END.starts_with(rest) {
                return Scan::Wait;
            }
            if rest.starts_with(END) {
                let text = self.paste.take().unwrap_or_default();
                events.push(InputEvent::Paste(text));
                return Scan::Advance(index + END.len());
            }
            return match parse_escape(&self.pending, index) {
                Escape::Wait => Scan::Wait,
                Escape::Done { next, outcome } => {
                    // Conhost turns control characters inside a paste into
                    // win32 key records: an Enter record is a newline, other
                    // records (modifier keys, chords) are not text.
                    if let Outcome::Win32(key) = outcome {
                        if key.down {
                            if let Some(ch) = win32_paste_char(&key) {
                                if let Some(paste) = self.paste.as_mut() {
                                    paste.push(ch);
                                }
                            }
                        }
                    }
                    Scan::Advance(next)
                }
            };
        }
        let byte = self.pending[index];
        if byte < 0x20 {
            if matches!(byte, b'\r' | b'\n' | b'\t') {
                if let Some(paste) = self.paste.as_mut() {
                    paste.push(byte as char);
                }
            }
            return Scan::Advance(index + 1);
        }
        if byte == 0x7f {
            return Scan::Advance(index + 1);
        }
        match decode_utf8(&self.pending, index) {
            Utf8::Wait => Scan::Wait,
            Utf8::Invalid => Scan::Advance(index + 1),
            Utf8::Char(ch, len) => {
                if let Some(paste) = self.paste.as_mut() {
                    paste.push(ch);
                }
                Scan::Advance(index + len)
            }
        }
    }
}

fn parse_escape(bytes: &[u8], index: usize) -> Escape {
    let Some(&second) = bytes.get(index + 1) else {
        return Escape::Wait;
    };
    match second {
        b'[' => parse_csi(bytes, index),
        b'O' => {
            let Some(&final_byte) = bytes.get(index + 2) else {
                return Escape::Wait;
            };
            let code = match final_byte {
                b'A' => KeyCode::Up,
                b'B' => KeyCode::Down,
                b'C' => KeyCode::Right,
                b'D' => KeyCode::Left,
                b'H' => KeyCode::Home,
                b'F' => KeyCode::End,
                _ => {
                    return Escape::Done {
                        next: index + 3,
                        outcome: Outcome::None,
                    }
                }
            };
            Escape::Done {
                next: index + 3,
                outcome: Outcome::Event(InputEvent::Key(code, KeyModifiers::NONE)),
            }
        }
        // ESC followed by Enter (CR or LF) is Alt+Enter.
        b'\r' | b'\n' => Escape::Done {
            next: index + 2,
            outcome: Outcome::Event(InputEvent::Key(KeyCode::Enter, KeyModifiers::ALT)),
        },
        // A doubled ESC is the Esc key followed by a new sequence.
        0x1b => Escape::Done {
            next: index + 1,
            outcome: Outcome::Event(InputEvent::Key(KeyCode::Esc, KeyModifiers::NONE)),
        },
        0x7f => Escape::Done {
            next: index + 2,
            outcome: Outcome::Event(InputEvent::Key(KeyCode::Backspace, KeyModifiers::ALT)),
        },
        byte if byte < 0x20 => {
            let outcome = match control_key(byte) {
                Some((code, modifiers)) => {
                    Outcome::Event(InputEvent::Key(code, modifiers | KeyModifiers::ALT))
                }
                None => Outcome::None,
            };
            Escape::Done {
                next: index + 2,
                outcome,
            }
        }
        _ => match decode_utf8(bytes, index + 1) {
            Utf8::Wait => Escape::Wait,
            Utf8::Invalid => Escape::Done {
                next: index + 2,
                outcome: Outcome::None,
            },
            Utf8::Char(ch, len) => Escape::Done {
                next: index + 1 + len,
                outcome: Outcome::Event(InputEvent::Key(KeyCode::Char(ch), KeyModifiers::ALT)),
            },
        },
    }
}

fn parse_csi(bytes: &[u8], index: usize) -> Escape {
    let mut end = index + 2;
    while end < bytes.len() && (0x20..=0x3f).contains(&bytes[end]) {
        end += 1;
    }
    if end >= bytes.len() {
        return Escape::Wait;
    }
    let final_byte = bytes[end];
    let next = end + 1;
    if !(0x40..=0x7e).contains(&final_byte) {
        return Escape::Done {
            next,
            outcome: Outcome::None,
        };
    }
    let params = &bytes[index + 2..end];
    if final_byte == b'_' {
        return match parse_win32(params) {
            Some(key) => Escape::Done {
                next,
                outcome: Outcome::Win32(key),
            },
            None => Escape::Done {
                next,
                outcome: Outcome::None,
            },
        };
    }
    let fields: Vec<Option<u32>> = if params.is_empty() {
        Vec::new()
    } else {
        params
            .split(|byte| *byte == b';')
            .map(|field| {
                std::str::from_utf8(field)
                    .ok()
                    .and_then(|text| text.parse().ok())
            })
            .collect()
    };
    let first = fields.first().copied().flatten();
    let modifier = fields
        .get(1)
        .copied()
        .flatten()
        .map(modifiers_from_param)
        .unwrap_or(KeyModifiers::NONE);
    let key = match final_byte {
        b'A' => Some(KeyCode::Up),
        b'B' => Some(KeyCode::Down),
        b'C' => Some(KeyCode::Right),
        b'D' => Some(KeyCode::Left),
        b'H' => Some(KeyCode::Home),
        b'F' => Some(KeyCode::End),
        b'Z' => Some(KeyCode::BackTab),
        b'~' => match first {
            Some(1) | Some(7) => Some(KeyCode::Home),
            Some(2) => Some(KeyCode::Insert),
            Some(3) => Some(KeyCode::Delete),
            Some(4) | Some(8) => Some(KeyCode::End),
            Some(5) => Some(KeyCode::PageUp),
            Some(6) => Some(KeyCode::PageDown),
            Some(200) => {
                return Escape::Done {
                    next,
                    outcome: Outcome::PasteStart,
                }
            }
            Some(201) => {
                return Escape::Done {
                    next,
                    outcome: Outcome::PasteEnd,
                }
            }
            _ => None,
        },
        // Focus reports, device-attribute replies, status reports and other
        // terminal answers are not input.
        _ => None,
    };
    match key {
        Some(code) => Escape::Done {
            next,
            outcome: Outcome::Event(InputEvent::Key(code, modifier)),
        },
        None => Escape::Done {
            next,
            outcome: Outcome::None,
        },
    }
}

/// xterm modifier parameter (1 = none, 2 = Shift, 3 = Alt, 5 = Ctrl, …).
fn modifiers_from_param(param: u32) -> KeyModifiers {
    if param < 2 {
        return KeyModifiers::NONE;
    }
    let bits = param - 1;
    let mut modifiers = KeyModifiers::NONE;
    if bits & 1 != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if bits & 2 != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    if bits & 4 != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }
    modifiers
}

fn parse_win32(params: &[u8]) -> Option<Win32Key> {
    let text = std::str::from_utf8(params).ok()?;
    let mut fields = text.split(';');
    let vk = fields.next()?.parse().ok()?;
    let _scan = fields.next()?.parse::<u32>().ok()?;
    let uc = fields.next()?.parse().ok()?;
    let down = fields.next()?.parse::<u32>().ok()? != 0;
    let states = fields.next()?.parse().ok()?;
    let repeat = fields.next()?.parse().ok()?;
    if fields.next().is_some() {
        return None;
    }
    Some(Win32Key {
        vk,
        uc,
        states,
        down,
        repeat,
    })
}

/// Translate one win32-input-mode key record into the editor's key terms.
fn win32_key(key: &Win32Key) -> Option<(KeyCode, KeyModifiers)> {
    let mut modifiers = KeyModifiers::NONE;
    if key.states & SHIFT_PRESSED != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if key.states & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }
    if key.states & (LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED) != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    let code = match key.vk {
        VK_BACK => KeyCode::Backspace,
        VK_TAB => {
            if modifiers.contains(KeyModifiers::SHIFT) {
                KeyCode::BackTab
            } else {
                KeyCode::Tab
            }
        }
        VK_RETURN => KeyCode::Enter,
        // Modifier keys alone carry no input.
        VK_SHIFT | VK_CONTROL | VK_MENU => return None,
        VK_ESCAPE => KeyCode::Esc,
        VK_PRIOR => KeyCode::PageUp,
        VK_NEXT => KeyCode::PageDown,
        VK_END => KeyCode::End,
        VK_HOME => KeyCode::Home,
        VK_LEFT => KeyCode::Left,
        VK_UP => KeyCode::Up,
        VK_RIGHT => KeyCode::Right,
        VK_DOWN => KeyCode::Down,
        VK_INSERT => KeyCode::Insert,
        VK_DELETE => KeyCode::Delete,
        _ => {
            let ch = match key.uc {
                0x09 => return Some((KeyCode::Tab, modifiers)),
                0x0d => return Some((KeyCode::Enter, modifiers)),
                0x7f => return Some((KeyCode::Backspace, modifiers)),
                // A control chord reports the letter's control code.
                uc @ 0x01..=0x1a => {
                    modifiers |= KeyModifiers::CONTROL;
                    char::from_u32(uc + 0x60)?
                }
                uc if uc >= 0x20 => char::from_u32(uc)?,
                // No character reported: a chord on an ASCII key still names
                // the key through its virtual key code.
                0 if (0x30..=0x5a).contains(&key.vk) => {
                    char::from_u32(key.vk)?.to_ascii_lowercase()
                }
                _ => return None,
            };
            KeyCode::Char(ch)
        }
    };
    Some((code, modifiers))
}

/// Text a win32 key record contributes inside a bracketed paste: Enter is the
/// pasted newline, printable characters are text, everything else is not.
fn win32_paste_char(key: &Win32Key) -> Option<char> {
    if key.vk == VK_RETURN {
        return Some(match key.uc {
            0x0a => '\n',
            _ => '\r',
        });
    }
    match key.uc {
        uc if (0x20..0x7f).contains(&uc) || uc > 0x7f => char::from_u32(uc),
        _ => None,
    }
}

fn control_key(byte: u8) -> Option<(KeyCode, KeyModifiers)> {
    match byte {
        0x08 => Some((KeyCode::Backspace, KeyModifiers::NONE)),
        0x09 => Some((KeyCode::Tab, KeyModifiers::NONE)),
        0x0a => Some((KeyCode::Char('j'), KeyModifiers::CONTROL)),
        0x0d => Some((KeyCode::Enter, KeyModifiers::NONE)),
        0x01..=0x1a => Some((
            KeyCode::Char((b'a' + byte - 1) as char),
            KeyModifiers::CONTROL,
        )),
        0x7f => Some((KeyCode::Backspace, KeyModifiers::NONE)),
        _ => None,
    }
}

fn decode_utf8(bytes: &[u8], index: usize) -> Utf8 {
    let first = bytes[index];
    if first < 0x80 {
        return Utf8::Char(first as char, 1);
    }
    let len = if first >= 0xf0 {
        4
    } else if first >= 0xe0 {
        3
    } else if first >= 0xc0 {
        2
    } else {
        return Utf8::Invalid;
    };
    if index + len > bytes.len() {
        return Utf8::Wait;
    }
    match std::str::from_utf8(&bytes[index..index + len]) {
        Ok(text) => match text.chars().next() {
            Some(ch) => Utf8::Char(ch, len),
            None => Utf8::Invalid,
        },
        Err(_) => Utf8::Invalid,
    }
}

/// Raw mode plus bracketed paste for the duration of one prompt. The drop
/// guard restores both on every path, including a panic while editing.
struct RawPrompt {
    active: bool,
    #[cfg(windows)]
    input: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    mode: u32,
}

impl RawPrompt {
    fn enter() -> Option<Self> {
        #[cfg(windows)]
        let (input, mode) = {
            use windows_sys::Win32::System::Console::{
                GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE,
            };
            let mut mode = 0;
            // SAFETY: the standard handle is borrowed and mode is writable.
            let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
            if unsafe { GetConsoleMode(input, &mut mode) } == 0 {
                return None;
            }
            (input, mode)
        };
        crossterm::terminal::enable_raw_mode().ok()?;
        let guard = Self {
            active: true,
            #[cfg(windows)]
            input,
            #[cfg(windows)]
            mode,
        };
        #[cfg(windows)]
        let mut guard = guard;
        // On Windows the input side switches to VT input plus win32-input-mode
        // so the raw console stream carries bracketed paste markers and full
        // modifier key records for [`VtInput`] to decode. If the console
        // refuses, nothing has been drawn yet and the caller falls back to the
        // plain read_line path.
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{
                GetConsoleMode, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_INPUT,
            };
            let mut raw = 0u32;
            // SAFETY: input is the borrowed stdin console handle.
            let vt_ok = unsafe { GetConsoleMode(guard.input, &mut raw) } != 0
                && unsafe { SetConsoleMode(guard.input, raw | ENABLE_VIRTUAL_TERMINAL_INPUT) } != 0;
            if !vt_ok {
                let _ = guard.restore();
                return None;
            }
            let _ = std::io::stderr().write_all(b"\x1b[?9001h");
            let _ = std::io::stderr().flush();
        }
        let _ = crossterm::execute!(std::io::stderr(), crossterm::event::EnableBracketedPaste);
        Some(guard)
    }

    fn restore(&mut self) -> bool {
        if !self.active {
            return true;
        }
        #[cfg(windows)]
        {
            let _ = std::io::stderr().write_all(b"\x1b[?9001l");
            let _ = std::io::stderr().flush();
        }
        let paste_restored =
            crossterm::execute!(std::io::stderr(), crossterm::event::DisableBracketedPaste).is_ok();
        #[cfg(windows)]
        let raw_restored = {
            use windows_sys::Win32::System::Console::SetConsoleMode;
            // SAFETY: input is the same borrowed console handle used at entry.
            // Crossterm's Windows disable only sets three bits, so restore the
            // complete saved mode instead (this also clears VT input mode).
            unsafe { SetConsoleMode(self.input, self.mode) != 0 }
        };
        #[cfg(not(windows))]
        let raw_restored = crossterm::terminal::disable_raw_mode().is_ok();
        self.active = !(paste_restored && raw_restored);
        paste_restored && raw_restored
    }
}

impl Drop for RawPrompt {
    fn drop(&mut self) {
        self.restore();
    }
}

/// Decoded events carried from one prompt to the next on Windows: a burst
/// that contained a submit also contained any type-ahead behind it, which
/// must not be lost between prompts (the plain path's buffered reader keeps
/// the same leftovers).
#[cfg(windows)]
fn carried() -> std::sync::MutexGuard<'static, std::collections::VecDeque<InputEvent>> {
    static CARRIED: std::sync::OnceLock<std::sync::Mutex<std::collections::VecDeque<InputEvent>>> =
        std::sync::OnceLock::new();
    CARRIED
        .get_or_init(|| std::sync::Mutex::new(std::collections::VecDeque::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Platform input source: the Windows decoder over the console input records
/// in VT input mode, or on Unix crossterm's event reader (which already
/// reports `Event::Paste`).
#[cfg(windows)]
struct Source {
    input: windows_sys::Win32::Foundation::HANDLE,
    parser: VtInput,
    queue: std::collections::VecDeque<InputEvent>,
    size: (u16, u16),
    high_surrogate: Option<u16>,
    eof: bool,
}

#[cfg(windows)]
impl Source {
    // winbase.h WAIT_* values returned by WaitForSingleObject.
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 0x102;

    fn new() -> Self {
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE};
        // SAFETY: the standard handle is borrowed, never closed here.
        let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        let mut queue = std::collections::VecDeque::new();
        // Events already decoded from a burst that outlived the previous
        // prompt (type-ahead) are delivered before any fresh input.
        {
            let mut pending = carried();
            std::mem::swap(&mut queue, &mut pending);
        }
        Self {
            input,
            parser: VtInput::new(),
            queue,
            size: terminal::size().unwrap_or((80, 24)),
            high_surrogate: None,
            eof: false,
        }
    }

    /// Hand decoded but unprocessed events (type-ahead) to the next prompt.
    fn carry(&mut self) {
        let mut pending = carried();
        while let Some(event) = self.queue.pop_front() {
            pending.push_back(event);
        }
    }

    fn next_event(&mut self) -> Option<InputEvent> {
        use windows_sys::Win32::System::Console::{
            PeekConsoleInputW, ReadConsoleInputW, INPUT_RECORD, KEY_EVENT, WINDOW_BUFFER_SIZE_EVENT,
        };
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        loop {
            if let Some(event) = self.queue.pop_front() {
                return Some(event);
            }
            if self.eof {
                return None;
            }
            // Wait with a timeout so a resize is noticed even when the console
            // reports no usable record; a WINDOW_BUFFER_SIZE_EVENT record also
            // wakes the wait and is handled below.
            // SAFETY: input is the borrowed stdin console handle.
            let wait = unsafe { WaitForSingleObject(self.input, 100) };
            if wait == Self::WAIT_TIMEOUT {
                if self.size_changed() {
                    return Some(InputEvent::Resize);
                }
                continue;
            }
            if wait != Self::WAIT_OBJECT_0 {
                self.eof = true;
                return None;
            }
            let mut records = [INPUT_RECORD::default(); 64];
            let mut bytes = Vec::new();
            let mut resized = false;
            // Drain every record already queued: one key press arrives as
            // several records (a win32-input-mode press and release are two
            // sequences, one record per character), and leaving the tail
            // behind would leak it into the next prompt as typed text.
            loop {
                let mut count = 0u32;
                // SAFETY: the console input handle is valid and the record
                // array is writable for its full length.
                let ok = unsafe {
                    ReadConsoleInputW(
                        self.input,
                        records.as_mut_ptr(),
                        records.len() as u32,
                        &mut count,
                    )
                };
                if ok == 0 {
                    self.eof = true;
                    return None;
                }
                for record in &records[..count as usize] {
                    match record.EventType as u32 {
                        KEY_EVENT => {
                            // SAFETY: EventType selects the key arm of the union.
                            let key = unsafe { record.Event.KeyEvent };
                            if key.bKeyDown == 0 {
                                continue;
                            }
                            // SAFETY: EventType selects the key arm of the union.
                            let unit = unsafe { key.uChar.UnicodeChar };
                            let Some(ch) = self.decode_unit(unit) else {
                                continue;
                            };
                            let mut encoded = [0u8; 4];
                            let text = ch.encode_utf8(&mut encoded);
                            for _ in 0..key.wRepeatCount.clamp(1, 64) {
                                bytes.extend_from_slice(text.as_bytes());
                            }
                        }
                        WINDOW_BUFFER_SIZE_EVENT => resized = true,
                        _ => {}
                    }
                }
                let mut probe = [INPUT_RECORD::default(); 1];
                let mut pending = 0u32;
                // SAFETY: PeekConsoleInputW copies at most one queued record
                // into probe and reports whether any record is queued.
                let peeked =
                    unsafe { PeekConsoleInputW(self.input, probe.as_mut_ptr(), 1, &mut pending) };
                if peeked == 0 || pending == 0 {
                    break;
                }
            }
            for event in self.parser.feed(&bytes) {
                self.queue.push_back(event);
            }
            if resized || self.size_changed() {
                self.queue.push_back(InputEvent::Resize);
            }
            if self.queue.is_empty() && self.parser.lone_escape() {
                // SAFETY: input is the borrowed stdin console handle.
                if unsafe { WaitForSingleObject(self.input, 30) } == Self::WAIT_TIMEOUT {
                    for event in self.parser.flush_escape() {
                        self.queue.push_back(event);
                    }
                }
            }
        }
    }

    /// VT input mode delivers the stream as UTF-16 code units; a surrogate
    /// pair arrives as two records and is reassembled here.
    fn decode_unit(&mut self, unit: u16) -> Option<char> {
        if (0xd800..=0xdbff).contains(&unit) {
            self.high_surrogate = Some(unit);
            return None;
        }
        if (0xdc00..=0xdfff).contains(&unit) {
            let high = self.high_surrogate.take()?;
            return char::decode_utf16([high, unit])
                .next()
                .and_then(|result| result.ok());
        }
        self.high_surrogate = None;
        char::from_u32(unit as u32)
    }

    fn size_changed(&mut self) -> bool {
        let size = terminal::size().unwrap_or((80, 24));
        if size == self.size {
            false
        } else {
            self.size = size;
            true
        }
    }
}

#[cfg(not(windows))]
struct Source;

#[cfg(not(windows))]
impl Source {
    fn new() -> Self {
        Source
    }

    fn next_event(&mut self) -> Option<InputEvent> {
        use crossterm::event::{self, Event, KeyEventKind};
        loop {
            match event::read() {
                Ok(Event::Key(key)) => {
                    if key.kind == KeyEventKind::Release {
                        continue;
                    }
                    return Some(InputEvent::Key(key.code, key.modifiers));
                }
                Ok(Event::Paste(text)) => return Some(InputEvent::Paste(text)),
                Ok(Event::Resize(_, _)) => return Some(InputEvent::Resize),
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    }
}

/// Read one prompt line with the inline editor. Returns `None` when raw mode
/// could not be armed (the caller then falls back to the plain `read_line`
/// path untouched, without anything having been drawn).
pub(crate) fn read_terminal_line(prompt: &str, latch: &AtomicBool) -> Option<LineRead> {
    let mut raw = RawPrompt::enter()?;
    let result = {
        let mut out = std::io::stderr().lock();
        let mut screen = Screen::new();
        let mut buffer = Buffer::new();
        let mut source = Source::new();
        screen.draw(&mut out, prompt, &buffer);
        let result = loop {
            let action = match source.next_event() {
                Some(InputEvent::Key(code, modifiers)) => match action_for_key(code, modifiers) {
                    Some(action) => action,
                    None => continue,
                },
                Some(InputEvent::Paste(text)) => Action::Paste(text),
                Some(InputEvent::Resize) => {
                    screen.draw(&mut out, prompt, &buffer);
                    continue;
                }
                None => break LineRead::Eof,
            };
            match apply(&mut buffer, action) {
                Step::Pending => screen.draw(&mut out, prompt, &buffer),
                Step::Submit(text) => {
                    screen.finish(&mut out, prompt, &buffer);
                    break if latch.load(Ordering::SeqCst) {
                        LineRead::Interrupt
                    } else {
                        LineRead::Line(text)
                    };
                }
                Step::Interrupt => {
                    screen.finish(&mut out, prompt, &buffer);
                    break LineRead::Interrupt;
                }
                Step::Eof => {
                    screen.finish(&mut out, prompt, &buffer);
                    break LineRead::Eof;
                }
            }
        };
        #[cfg(windows)]
        source.carry();
        result
    };
    raw.restore();
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer_at(text: &str, cursor: usize) -> Buffer {
        Buffer {
            text: text.to_string(),
            cursor,
        }
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Option<Action> {
        action_for_key(code, modifiers)
    }

    /// Typing lands at the cursor, so mid-line editing is possible at all.
    #[test]
    fn insert_at_cursor_edits_mid_line() {
        let mut buffer = Buffer::new();
        for ch in "helo".chars() {
            buffer.insert_char(ch);
        }
        buffer.move_left();
        buffer.insert_char('l');
        assert_eq!(buffer.text(), "hello");
        assert_eq!(buffer.cursor(), 4);
    }

    /// Backspace and Delete remove the character on their own side of the
    /// cursor and are harmless at the buffer edges.
    #[test]
    fn backspace_and_delete_respect_cursor_and_edges() {
        let mut buffer = buffer_at("abc", 0);
        buffer.backspace();
        assert_eq!(buffer.text(), "abc");
        buffer.delete();
        assert_eq!(buffer.text(), "bc");

        let mut buffer = buffer_at("abc", 3);
        buffer.delete();
        assert_eq!(buffer.text(), "abc");
        buffer.backspace();
        assert_eq!(buffer.text(), "ab");

        let mut buffer = buffer_at("abc", 1);
        buffer.backspace();
        assert_eq!(buffer.text(), "bc");
        assert_eq!(buffer.cursor(), 0);
    }

    /// Alt+B / Alt+F move by whitespace-delimited words and Ctrl+W deletes the
    /// word before the cursor, all without touching the rest of the text.
    #[test]
    fn word_movement_and_delete_word() {
        let mut buffer = buffer_at("alpha beta  gamma", 17);
        buffer.word_left();
        assert_eq!(buffer.cursor(), 12);
        buffer.word_left();
        assert_eq!(buffer.cursor(), 6);
        buffer.word_right();
        assert_eq!(buffer.cursor(), 10);

        buffer.delete_word_before();
        assert_eq!(buffer.text(), "alpha   gamma");
        assert_eq!(buffer.cursor(), 6);

        // Deleting from the end of a word's trailing blanks removes the
        // blanks together with the word, like the shell's Ctrl+W.
        let mut buffer = buffer_at("alpha beta  gamma", 12);
        buffer.delete_word_before();
        assert_eq!(buffer.text(), "alpha gamma");
        assert_eq!(buffer.cursor(), 6);
    }

    /// Up/Down move between buffer lines keeping the character column and
    /// clamp at the end of shorter lines; movement is bounded by the buffer.
    #[test]
    fn multiline_up_down_keep_column_and_clamp() {
        let mut buffer = buffer_at("abc\nde\nfghi", 3);
        buffer.move_down();
        assert_eq!(buffer.cursor(), 6);
        buffer.move_down();
        assert_eq!(buffer.cursor(), 9);
        buffer.move_up();
        assert_eq!(buffer.cursor(), 6);
        buffer.move_up();
        assert_eq!(buffer.cursor(), 2);
        buffer.move_up();
        assert_eq!(buffer.cursor(), 2);

        let mut buffer = buffer_at("abc\ndefgh", 1);
        buffer.move_down();
        assert_eq!(buffer.cursor(), 5);
        buffer.move_down();
        assert_eq!(buffer.cursor(), 5);
    }

    /// Left/Right step over newlines as ordinary characters and stop at the
    /// buffer ends.
    #[test]
    fn left_right_cross_newlines() {
        let mut buffer = buffer_at("ab\ncd", 2);
        buffer.move_right();
        assert_eq!(buffer.cursor(), 3);
        buffer.move_left();
        assert_eq!(buffer.cursor(), 2);
        buffer.move_left();
        buffer.move_left();
        buffer.move_left();
        assert_eq!(buffer.cursor(), 0);
        buffer.move_left();
        assert_eq!(buffer.cursor(), 0);
        for _ in 0..10 {
            buffer.move_right();
        }
        assert_eq!(buffer.cursor(), 5);
    }

    /// Home/End and Ctrl+A/Ctrl+E are line-local, which is what makes them
    /// useful in a multiline buffer.
    #[test]
    fn line_start_and_end_are_line_local() {
        let mut buffer = buffer_at("abc\ndef\nghi", 6);
        buffer.move_line_start();
        assert_eq!(buffer.cursor(), 4);
        buffer.move_line_end();
        assert_eq!(buffer.cursor(), 7);

        let mut buffer = buffer_at("abc\ndef", 5);
        buffer.move_line_end();
        assert_eq!(buffer.cursor(), 7);
        buffer.move_line_start();
        assert_eq!(buffer.cursor(), 4);
    }

    /// Multiline edits compose: a newline insert after an up/down move lands
    /// in the middle of the buffer in the right place.
    #[test]
    fn newline_inserts_inside_a_multiline_buffer() {
        let mut buffer = buffer_at("abc\ndef", 5);
        assert_eq!(apply(&mut buffer, Action::InsertNewline), Step::Pending);
        assert_eq!(buffer.text(), "abc\nd\nef");
        assert_eq!(buffer.cursor(), 6);
    }

    /// Ctrl+U is the whole-buffer delete, cursor included.
    #[test]
    fn ctrl_u_deletes_the_whole_buffer() {
        let mut buffer = buffer_at("one\ntwo\nthree", 5);
        assert_eq!(apply(&mut buffer, Action::Clear), Step::Pending);
        assert!(buffer.is_empty());
        assert_eq!(buffer.cursor(), 0);
    }

    /// Ctrl+C clears a non-empty buffer and stays at the prompt, and only an
    /// empty buffer ends the prompt (current exit semantics).
    #[test]
    fn ctrl_c_clears_then_exits_on_empty() {
        let mut buffer = buffer_at("draft", 2);
        assert_eq!(apply(&mut buffer, Action::Interrupt), Step::Pending);
        assert!(buffer.is_empty());
        assert_eq!(buffer.cursor(), 0);
        assert_eq!(apply(&mut buffer, Action::Interrupt), Step::Interrupt);
    }

    /// Ctrl+D ends the prompt only on an empty buffer; on typed text it is
    /// inert rather than discarding the user's draft.
    #[test]
    fn ctrl_d_ends_only_on_empty_buffer() {
        let mut buffer = buffer_at("draft", 5);
        assert_eq!(apply(&mut buffer, Action::Eof), Step::Pending);
        assert_eq!(buffer.text(), "draft");
        buffer.clear();
        assert_eq!(apply(&mut buffer, Action::Eof), Step::Eof);
    }

    /// Enter submits the buffer content as one string — newlines and inner
    /// spacing included, no trimming here (the loop keeps its own trim).
    #[test]
    fn submit_returns_buffer_content_as_is() {
        let mut buffer = buffer_at("first\nsecond ", 6);
        assert_eq!(
            apply(&mut buffer, Action::Submit),
            Step::Submit("first\nsecond ".to_string())
        );

        let mut empty = Buffer::new();
        assert_eq!(
            apply(&mut empty, Action::Submit),
            Step::Submit(String::new())
        );
    }

    /// Every documented newline chord maps to a newline and plain Enter maps
    /// to submit: Shift+Enter where reported, Alt+Enter and Ctrl+J everywhere,
    /// plus Ctrl+Enter — the shape Windows conhost gives a delivered LF, which
    /// is what a pasted newline arrives as there.
    #[test]
    fn key_mapping_newline_chords_and_submit() {
        assert_eq!(
            key(KeyCode::Enter, KeyModifiers::NONE),
            Some(Action::Submit)
        );
        assert_eq!(
            key(KeyCode::Enter, KeyModifiers::SHIFT),
            Some(Action::InsertNewline)
        );
        assert_eq!(
            key(KeyCode::Enter, KeyModifiers::ALT),
            Some(Action::InsertNewline)
        );
        assert_eq!(
            key(KeyCode::Enter, KeyModifiers::CONTROL),
            Some(Action::InsertNewline)
        );
        assert_eq!(
            key(KeyCode::Char('j'), KeyModifiers::CONTROL),
            Some(Action::InsertNewline)
        );
    }

    /// Ctrl+C maps to the clear-or-exit action, Ctrl+U to clear, Ctrl+D to
    /// EOF, and the remaining control chords to navigation/editing.
    #[test]
    fn key_mapping_control_chords() {
        assert_eq!(
            key(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Some(Action::Interrupt)
        );
        assert_eq!(
            key(KeyCode::Char('u'), KeyModifiers::CONTROL),
            Some(Action::Clear)
        );
        assert_eq!(
            key(KeyCode::Char('d'), KeyModifiers::CONTROL),
            Some(Action::Eof)
        );
        assert_eq!(
            key(KeyCode::Char('a'), KeyModifiers::CONTROL),
            Some(Action::LineStart)
        );
        assert_eq!(
            key(KeyCode::Char('e'), KeyModifiers::CONTROL),
            Some(Action::LineEnd)
        );
        assert_eq!(
            key(KeyCode::Char('w'), KeyModifiers::CONTROL),
            Some(Action::DeleteWordBefore)
        );
        assert_eq!(
            key(KeyCode::Char('b'), KeyModifiers::ALT),
            Some(Action::WordLeft)
        );
        assert_eq!(
            key(KeyCode::Char('f'), KeyModifiers::ALT),
            Some(Action::WordRight)
        );
    }

    /// Navigation and editing keys map one-to-one; shifted letters are typed
    /// characters, not chords.
    #[test]
    fn key_mapping_navigation_editing_and_typing() {
        assert_eq!(
            key(KeyCode::Left, KeyModifiers::NONE),
            Some(Action::MoveLeft)
        );
        assert_eq!(
            key(KeyCode::Right, KeyModifiers::NONE),
            Some(Action::MoveRight)
        );
        assert_eq!(key(KeyCode::Up, KeyModifiers::NONE), Some(Action::MoveUp));
        assert_eq!(
            key(KeyCode::Down, KeyModifiers::NONE),
            Some(Action::MoveDown)
        );
        assert_eq!(
            key(KeyCode::Home, KeyModifiers::NONE),
            Some(Action::LineStart)
        );
        assert_eq!(key(KeyCode::End, KeyModifiers::NONE), Some(Action::LineEnd));
        assert_eq!(
            key(KeyCode::Backspace, KeyModifiers::NONE),
            Some(Action::Backspace)
        );
        assert_eq!(
            key(KeyCode::Delete, KeyModifiers::NONE),
            Some(Action::Delete)
        );

        assert_eq!(
            key(KeyCode::Char('a'), KeyModifiers::NONE),
            Some(Action::Insert('a'))
        );
        // Shifted typing: the uppercase character must be inserted, not
        // confused with a chord.
        assert_eq!(
            key(KeyCode::Char('A'), KeyModifiers::SHIFT),
            Some(Action::Insert('A'))
        );
    }

    /// Out-of-scope keys are ignored instead of mutating the buffer: Tab
    /// completion, Esc, function keys and unbound control chords.
    #[test]
    fn key_mapping_ignores_out_of_scope_keys() {
        assert_eq!(key(KeyCode::Tab, KeyModifiers::NONE), None);
        assert_eq!(key(KeyCode::Esc, KeyModifiers::NONE), None);
        assert_eq!(key(KeyCode::F(1), KeyModifiers::NONE), None);
        assert_eq!(key(KeyCode::Char('x'), KeyModifiers::CONTROL), None);
        assert_eq!(key(KeyCode::Char('z'), KeyModifiers::ALT), None);
    }

    /// A bracketed paste inserts its text — newlines included — in one step
    /// and never submits; CRLF/CR normalise to newlines and stray control
    /// characters are dropped, while a tab survives.
    #[test]
    fn paste_inserts_multiline_text_without_submitting() {
        let mut buffer = buffer_at("> ", 2);
        let step = apply(
            &mut buffer,
            Action::Paste("one\r\ntwo\rthree\u{7}\tfour".to_string()),
        );
        assert_eq!(step, Step::Pending);
        assert_eq!(buffer.text(), "> one\ntwo\nthree\tfour");
        assert_eq!(buffer.cursor(), buffer.text().len());

        // A paste arriving mid-buffer lands at the cursor.
        let mut buffer = buffer_at("ab", 1);
        assert_eq!(
            apply(&mut buffer, Action::Paste("X\nY".to_string())),
            Step::Pending
        );
        assert_eq!(buffer.text(), "aX\nYb");
    }

    /// Wrapping breaks long lines at the terminal width with the prompt on
    /// the first row, and the cursor lands on the right visual row/column.
    #[test]
    fn layout_wraps_at_width_and_places_cursor() {
        let buffer = buffer_at("abcdefghij", 10);
        let frame = layout("> ", &buffer, 10);
        assert_eq!(frame.rows, vec!["> abcdefgh".to_string(), "ij".to_string()]);
        assert_eq!((frame.cursor_row, frame.cursor_col), (1, 2));

        // Cursor mid-text on the first visual row.
        let buffer = buffer_at("abcdefghij", 3);
        let frame = layout("> ", &buffer, 10);
        assert_eq!((frame.cursor_row, frame.cursor_col), (0, 5));
    }

    /// A cursor exactly at the wrap boundary is shown at column 0 of the next
    /// row, and that row exists even when the buffer has no more text.
    #[test]
    fn layout_cursor_on_wrap_boundary_moves_to_next_row() {
        let buffer = buffer_at("abcdefgh", 8);
        let frame = layout("> ", &buffer, 10);
        assert_eq!(frame.rows, vec!["> abcdefgh".to_string(), String::new()]);
        assert_eq!((frame.cursor_row, frame.cursor_col), (1, 0));
    }

    /// Wide characters count two columns: wrapping and the cursor column must
    /// match what the terminal draws for CJK text.
    #[test]
    fn layout_measures_wide_characters() {
        // 2 (prompt) + 3*2 = 8 = width: the three wide characters fit exactly.
        let buffer = buffer_at("中中中", 9);
        let frame = layout("> ", &buffer, 8);
        assert_eq!(frame.rows, vec!["> 中中中".to_string(), String::new()]);
        assert_eq!((frame.cursor_row, frame.cursor_col), (1, 0));

        // A fourth wide character wraps to the next row; cursor after it.
        let buffer = buffer_at("中中中中", 12);
        let frame = layout("> ", &buffer, 8);
        assert_eq!(frame.rows, vec!["> 中中中".to_string(), "中".to_string()]);
        assert_eq!((frame.cursor_row, frame.cursor_col), (1, 2));

        // Cursor after the first wide character sits at column 2+2 = 4.
        let buffer = buffer_at("中中中", 3);
        let frame = layout("> ", &buffer, 8);
        assert_eq!((frame.cursor_row, frame.cursor_col), (0, 4));
    }

    /// Buffer newlines start a new visual row without repeating the prompt,
    /// and tabs expand to the next 8-column stop in the measured row.
    #[test]
    fn layout_rows_follow_buffer_newlines_and_expand_tabs() {
        let buffer = buffer_at("ab\ncd", 5);
        let frame = layout("> ", &buffer, 20);
        assert_eq!(frame.rows, vec!["> ab".to_string(), "cd".to_string()]);
        assert_eq!((frame.cursor_row, frame.cursor_col), (1, 2));

        let buffer = buffer_at("a\tb", 3);
        let frame = layout("", &buffer, 20);
        assert_eq!(frame.rows, vec!["a       b".to_string()]);
        assert_eq!((frame.cursor_row, frame.cursor_col), (0, 9));
    }

    /// A width narrower than the prompt still yields a valid frame instead of
    /// panicking or losing the buffer text.
    #[test]
    fn layout_tolerates_prompt_wider_than_terminal() {
        let buffer = buffer_at("ab", 2);
        let frame = layout("> ", &buffer, 2);
        assert_eq!(frame.rows, vec!["ab".to_string(), String::new()]);
        assert_eq!((frame.cursor_row, frame.cursor_col), (1, 0));
    }

    fn key_event(code: KeyCode, modifiers: KeyModifiers) -> InputEvent {
        InputEvent::Key(code, modifiers)
    }

    /// One win32-input-mode key record, as Windows Terminal sends it when the
    /// console asked for `ESC[?9001h`.
    fn win32_record(vk: u32, uc: u32, states: u32, down: bool) -> String {
        format!("\x1b[{vk};0;{uc};{};{states};1_", if down { 1 } else { 0 })
    }

    /// Win32-input-mode key records (the encoding Windows Terminal speaks in
    /// on Windows) decode to the same key terms the key map is tested with:
    /// typed characters, Shift+Enter, Alt+Enter, Ctrl+J, Ctrl+C and the
    /// navigation keys, while key releases and bare modifier presses are not
    /// input.
    #[test]
    fn vt_input_decodes_win32_key_records() {
        let mut input = VtInput::new();
        let mut bytes = String::new();
        bytes.push_str(&win32_record(0x41, 0x61, 0, true)); // 'a' press
        bytes.push_str(&win32_record(0x41, 0x61, 0, false)); // 'a' release
        bytes.push_str(&win32_record(0x11, 0, LEFT_CTRL_PRESSED, true)); // Ctrl alone
        bytes.push_str(&win32_record(0x0d, 0x0d, SHIFT_PRESSED, true)); // Shift+Enter
        bytes.push_str(&win32_record(0x0d, 0x0d, LEFT_ALT_PRESSED, true)); // Alt+Enter
        bytes.push_str(&win32_record(0x4a, 0x0a, LEFT_CTRL_PRESSED, true)); // Ctrl+J
        bytes.push_str(&win32_record(0x43, 0x03, LEFT_CTRL_PRESSED, true)); // Ctrl+C
        bytes.push_str(&win32_record(0x25, 0, 0, true)); // Left
        bytes.push_str(&win32_record(0x26, 0, 0, true)); // Up
        bytes.push_str(&win32_record(0x24, 0, 0, true)); // Home
        bytes.push_str(&win32_record(0x2e, 0, 0, true)); // Delete
        bytes.push_str(&win32_record(0x08, 0x08, 0, true)); // Backspace
        let events = input.feed(bytes.as_bytes());
        assert_eq!(
            events,
            vec![
                key_event(KeyCode::Char('a'), KeyModifiers::NONE),
                key_event(KeyCode::Enter, KeyModifiers::SHIFT),
                key_event(KeyCode::Enter, KeyModifiers::ALT),
                key_event(KeyCode::Char('j'), KeyModifiers::CONTROL),
                key_event(KeyCode::Char('c'), KeyModifiers::CONTROL),
                key_event(KeyCode::Left, KeyModifiers::NONE),
                key_event(KeyCode::Up, KeyModifiers::NONE),
                key_event(KeyCode::Home, KeyModifiers::NONE),
                key_event(KeyCode::Delete, KeyModifiers::NONE),
                key_event(KeyCode::Backspace, KeyModifiers::NONE),
            ]
        );
    }

    /// End-to-end through the key map: the win32 records decode to the actions
    /// the editor needs — Shift+Enter newline, plain Enter submit, Ctrl+C
    /// interrupt — so VT input mode does not regress Shift+Enter distinctness.
    #[test]
    fn vt_input_win32_records_map_to_editor_actions() {
        let mut input = VtInput::new();
        let mut bytes = String::new();
        bytes.push_str(&win32_record(0x0d, 0x0d, SHIFT_PRESSED, true));
        bytes.push_str(&win32_record(0x0d, 0x0d, 0, true));
        bytes.push_str(&win32_record(0x43, 0x03, LEFT_CTRL_PRESSED, true));
        bytes.push_str(&win32_record(0x4a, 0x0a, LEFT_CTRL_PRESSED, true));
        let events = input.feed(bytes.as_bytes());
        let actions: Vec<_> = events
            .into_iter()
            .map(|event| match event {
                InputEvent::Key(code, modifiers) => action_for_key(code, modifiers),
                _ => None,
            })
            .collect();
        assert_eq!(
            actions,
            vec![
                Some(Action::InsertNewline),
                Some(Action::Submit),
                Some(Action::Interrupt),
                Some(Action::InsertNewline),
            ]
        );
    }

    /// Legacy VT input (what a terminal without win32-input-mode sends): UTF-8
    /// text, control bytes, arrow/Home/End/Delete sequences, Alt+letter and
    /// Alt+Enter all decode without a terminfo lookup.
    #[test]
    fn vt_input_decodes_legacy_sequences() {
        let mut input = VtInput::new();
        let events = input.feed(
            "a中\x03\x04\x0a\x0d\x7f\x1b[A\x1b[B\x1b[C\x1b[D\x1b[H\x1b[F\x1b[3~\x1b[5~\x1b[6~\x1b[1~\x1b[4~\x1bOH\x1bOF\x1bb\x1b\r"
                .as_bytes(),
        );
        assert_eq!(
            events,
            vec![
                key_event(KeyCode::Char('a'), KeyModifiers::NONE),
                key_event(KeyCode::Char('中'), KeyModifiers::NONE),
                key_event(KeyCode::Char('c'), KeyModifiers::CONTROL),
                key_event(KeyCode::Char('d'), KeyModifiers::CONTROL),
                key_event(KeyCode::Char('j'), KeyModifiers::CONTROL),
                key_event(KeyCode::Enter, KeyModifiers::NONE),
                key_event(KeyCode::Backspace, KeyModifiers::NONE),
                key_event(KeyCode::Up, KeyModifiers::NONE),
                key_event(KeyCode::Down, KeyModifiers::NONE),
                key_event(KeyCode::Right, KeyModifiers::NONE),
                key_event(KeyCode::Left, KeyModifiers::NONE),
                key_event(KeyCode::Home, KeyModifiers::NONE),
                key_event(KeyCode::End, KeyModifiers::NONE),
                key_event(KeyCode::Delete, KeyModifiers::NONE),
                key_event(KeyCode::PageUp, KeyModifiers::NONE),
                key_event(KeyCode::PageDown, KeyModifiers::NONE),
                key_event(KeyCode::Home, KeyModifiers::NONE),
                key_event(KeyCode::End, KeyModifiers::NONE),
                key_event(KeyCode::Home, KeyModifiers::NONE),
                key_event(KeyCode::End, KeyModifiers::NONE),
                key_event(KeyCode::Char('b'), KeyModifiers::ALT),
                key_event(KeyCode::Enter, KeyModifiers::ALT),
            ]
        );
    }

    /// Bracketed paste in raw text form: the markers are consumed and the
    /// whole pasted text (newlines and wide characters included) arrives as
    /// one Paste item, never as a submit key.
    #[test]
    fn vt_input_decodes_bracketed_paste_text() {
        let mut input = VtInput::new();
        let events = input.feed("ab\x1b[200~line1\nline2中\x1b[201~z".as_bytes());
        assert_eq!(
            events,
            vec![
                key_event(KeyCode::Char('a'), KeyModifiers::NONE),
                key_event(KeyCode::Char('b'), KeyModifiers::NONE),
                InputEvent::Paste("line1\nline2中".to_string()),
                key_event(KeyCode::Char('z'), KeyModifiers::NONE),
            ]
        );
    }

    /// In win32-input-mode conhost turns the control characters inside a
    /// bracketed paste into win32 key records: LF arrives as Ctrl+Enter
    /// (uc 0x0A), CR as Enter (uc 0x0D), with modifier presses around them.
    /// Inside the paste the Enters are newline text and the modifier records
    /// are ignored; the CR+LF pair normalises to one newline on apply.
    #[test]
    fn vt_input_paste_handles_win32_records_inside_markers() {
        let mut input = VtInput::new();
        let mut bytes = String::from("\x1b[200~line1");
        bytes.push_str(&win32_record(0x11, 0, LEFT_CTRL_PRESSED, true));
        bytes.push_str(&win32_record(0x0d, 0x0a, LEFT_CTRL_PRESSED, true));
        bytes.push_str(&win32_record(0x0d, 0x0a, LEFT_CTRL_PRESSED, false));
        bytes.push_str(&win32_record(0x11, 0, 0, false));
        bytes.push_str("line2");
        bytes.push_str(&win32_record(0x0d, 0x0d, 0, true)); // CR
        bytes.push_str(&win32_record(0x0d, 0x0d, 0, false));
        bytes.push_str(&win32_record(0x0d, 0x0a, LEFT_CTRL_PRESSED, true)); // LF
        bytes.push_str(&win32_record(0x0d, 0x0a, 0, false));
        bytes.push_str(&win32_record(0x43, 0x43, SHIFT_PRESSED, true)); // Shift+C
        bytes.push_str("\x1b[201~");
        let events = input.feed(bytes.as_bytes());
        assert_eq!(
            events,
            vec![InputEvent::Paste("line1\nline2\r\nC".to_string())]
        );

        // The paste applies as ordinary buffer text: newlines land in the
        // buffer, the CRLF pair becomes one newline, and nothing submits.
        let mut buffer = Buffer::new();
        let mut step = Step::Pending;
        for event in events {
            if let InputEvent::Paste(text) = event {
                step = apply(&mut buffer, Action::Paste(text));
            }
        }
        assert_eq!(step, Step::Pending);
        assert_eq!(buffer.text(), "line1\nline2\nC");
    }

    /// Split reads keep working: partial escapes, partial UTF-8, split paste
    /// markers and split win32 records stay buffered until their bytes arrive.
    #[test]
    fn vt_input_buffers_split_sequences() {
        let mut input = VtInput::new();
        assert!(input.feed(b"\x1b").is_empty());
        assert!(input.feed(b"[").is_empty());
        assert!(input.feed(b"20").is_empty());
        assert!(input.feed(b"0~par").is_empty());
        assert!(input.feed("t\x1b[2".as_bytes()).is_empty());
        assert_eq!(
            input.feed(b"01~"),
            vec![InputEvent::Paste("part".to_string())]
        );

        let wide = "中".as_bytes().to_vec();
        let mut input = VtInput::new();
        assert!(input.feed(&wide[..2]).is_empty());
        assert_eq!(
            input.feed(&wide[2..]),
            vec![key_event(KeyCode::Char('中'), KeyModifiers::NONE)]
        );

        let record = win32_record(0x41, 0x61, 0, true);
        let bytes = record.as_bytes();
        let mut input = VtInput::new();
        assert!(input.feed(&bytes[..7]).is_empty());
        assert_eq!(
            input.feed(&bytes[7..]),
            vec![key_event(KeyCode::Char('a'), KeyModifiers::NONE)]
        );
    }

    /// A lone ESC is ambiguous (Esc key vs the start of an Alt chord): it is
    /// held until the driver flushes it after no follow-up byte arrives, and
    /// an Alt chord's second byte arriving first still decodes as Alt+key.
    #[test]
    fn vt_input_lone_escape_flushes_to_esc_key() {
        let mut input = VtInput::new();
        assert!(input.feed(b"\x1b").is_empty());
        assert!(input.lone_escape());
        assert_eq!(
            input.flush_escape(),
            vec![key_event(KeyCode::Esc, KeyModifiers::NONE)]
        );
        assert!(!input.lone_escape());

        let mut input = VtInput::new();
        assert!(input.feed(b"\x1b").is_empty());
        assert_eq!(
            input.feed(b"b"),
            vec![key_event(KeyCode::Char('b'), KeyModifiers::ALT)]
        );
        assert!(!input.lone_escape());
    }

    /// Terminal replies and other unknown sequences are ignored instead of
    /// leaking characters into the buffer; modifier parameters on legacy
    /// arrow keys are honoured.
    #[test]
    fn vt_input_ignores_unknown_sequences() {
        let mut input = VtInput::new();
        let events = input.feed(b"\x1b[?1;2c\x1b[I\x1b[O\x1b[1;5D");
        assert_eq!(
            events,
            vec![key_event(KeyCode::Left, KeyModifiers::CONTROL)]
        );
    }
}

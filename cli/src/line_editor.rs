//! Inline multiline line editor for the `--longer` / `session resume` prompt.
//!
//! The editing core — [`Buffer`], [`Action`], [`action_for_key`], [`apply`]
//! and the display [`layout`] — is pure and unit-tested. The short driver at
//! the bottom of the file is the only part that touches crossterm events and
//! the terminal. The editor is inline only: prompt and buffer are drawn over
//! stderr without an alternate screen, status bar, pinned input box or mouse
//! capture, so the submitted content flows into normal scrollback. Raw mode
//! and bracketed paste are armed only while a line is being read and are
//! restored by a drop guard on every exit path — submit, EOF, interrupt,
//! read error and panic — leaving turn output rendering untouched.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::cursor::{MoveDown, MoveToColumn, MoveUp};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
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
        let _ = crossterm::execute!(std::io::stderr(), crossterm::event::EnableBracketedPaste);
        Some(guard)
    }

    fn restore(&mut self) -> bool {
        if !self.active {
            return true;
        }
        let paste_restored =
            crossterm::execute!(std::io::stderr(), crossterm::event::DisableBracketedPaste).is_ok();
        #[cfg(windows)]
        let raw_restored = {
            use windows_sys::Win32::System::Console::SetConsoleMode;
            // SAFETY: input is the same borrowed console handle used at entry.
            // Crossterm's Windows disable only sets three bits, so restore the
            // complete saved mode instead.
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

/// Read one prompt line with the inline editor. Returns `None` when raw mode
/// could not be armed (the caller then falls back to the plain `read_line`
/// path untouched, without anything having been drawn).
pub(crate) fn read_terminal_line(prompt: &str, latch: &AtomicBool) -> Option<LineRead> {
    let mut raw = RawPrompt::enter()?;
    let result = {
        let mut out = std::io::stderr().lock();
        let mut screen = Screen::new();
        let mut buffer = Buffer::new();
        screen.draw(&mut out, prompt, &buffer);
        loop {
            let action = match event::read() {
                Ok(Event::Key(key)) => {
                    if key.kind == KeyEventKind::Release {
                        continue;
                    }
                    match action_for_key(key.code, key.modifiers) {
                        Some(action) => action,
                        None => continue,
                    }
                }
                Ok(Event::Paste(text)) => Action::Paste(text),
                Ok(Event::Resize(_, _)) => {
                    screen.draw(&mut out, prompt, &buffer);
                    continue;
                }
                Ok(_) => continue,
                Err(_) => break LineRead::Eof,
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
        }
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
}

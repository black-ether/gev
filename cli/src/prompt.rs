use std::io::{BufRead, Write};

use super::clipboard::platform_clipboard_copy;

// ---- Terminal prompting (A8b) --------------------
//
// The setup dialogue's presentation seam. The real
// terminal implementation writes prompts to stderr
// (stdout stays the answer channel) and reads from
// stdin; crossterm serves the raw-mode surfaces —
// the secret prompt (plan B3: std has no echo
// control on either platform) and, since the A8e
// follow-up, the `gev model` picker's key loop.
// Tests drive the same seam with a scripted
// prompt, so the whole flow is testable without a
// real TTY and no mocking framework is involved.

pub(super) trait Prompt {
    /// Whether prompts can run at all: an
    /// interactive terminal is attached. When this
    /// is false the flow must refuse, never read.
    fn interactive(&self) -> bool;
    /// Whether this prompt is the REAL terminal
    /// (the interactive `gev model` picker drives
    /// crossterm raw mode directly and opens only
    /// over it — a scripted seam, however
    /// interactive it claims to be, gets the plain
    /// status report instead).
    fn is_terminal(&self) -> bool {
        false
    }
    /// A progress/explanation line (stderr in the
    /// real terminal; recorded under test).
    fn note(&mut self, text: &str);
    /// Copy `text` to the system clipboard by the
    /// platform's mechanism (the Win32 clipboard
    /// API on Windows, an OSC 52 sequence on
    /// stderr elsewhere) and report whether the
    /// copy succeeded. Only the real terminal
    /// attempts anything; scripted seams record
    /// the attempt and script its outcome. The
    /// default attempts nothing and reports
    /// failure, so a seam that does not model a
    /// terminal can never claim a copy.
    fn copy_to_clipboard(&mut self, _text: &str) -> bool {
        false
    }
    /// A visible one-line answer; `None` when the
    /// user cancels (Esc/Ctrl-C) or input ends.
    fn line(&mut self, label: &str) -> Option<String>;
    /// A masked one-line answer (the API key);
    /// `None` on cancel/end. The value is never
    /// echoed, logged or placed in argv.
    fn secret(&mut self, label: &str) -> Option<String>;
    #[allow(dead_code)]
    fn secret_setup(&self) -> SecretSetup {
        SecretSetup::Unused
    }
    /// An explicit yes/no: only an entered `y`
    /// (any case) is yes — the consent discipline
    /// (an accidental or empty answer is no).
    fn confirm(&mut self, label: &str) -> bool;
}

pub(super) struct TerminalPrompt {
    interactive: bool,
    secret_setup: SecretSetup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SecretSetup {
    Unused,
    // Crossterm's synchronous read returned, but its static reader and
    // platform event source have no scoped teardown API.
    ReaderRetained,
    RestorationUncertain,
}

impl TerminalPrompt {
pub(super)     fn new() -> TerminalPrompt {
        use std::io::IsTerminal;
        TerminalPrompt {
            interactive: std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
            secret_setup: SecretSetup::Unused,
        }
    }

pub(super)     fn read_line(&self, label: &str) -> Option<String> {
        eprint!("{label}");
        let _ = std::io::stderr().flush();
        let mut buf = String::new();
        match std::io::stdin().lock().read_line(&mut buf) {
            Ok(0) => None,
            Ok(_) => Some(buf.trim_end_matches(['\n', '\r']).to_string()),
            Err(_) => None,
        }
    }
}

impl Prompt for TerminalPrompt {
    fn interactive(&self) -> bool {
        self.interactive
    }

    fn is_terminal(&self) -> bool {
        self.interactive
    }

    fn note(&mut self, text: &str) {
        eprintln!("{text}");
    }

    fn copy_to_clipboard(&mut self, text: &str) -> bool {
        platform_clipboard_copy(text)
    }

    fn line(&mut self, label: &str) -> Option<String> {
        if !self.interactive {
            return None;
        }
        self.read_line(label)
    }

    fn secret(&mut self, label: &str) -> Option<String> {
        if !self.interactive {
            return None;
        }
        eprint!("{label}");
        let _ = std::io::stderr().flush();
        let prior = self.secret_setup;
        self.secret_setup = SecretSetup::RestorationUncertain;
        let Some(mut raw) = SecretRawMode::enter() else {
            return None;
        };
        // Bracketed paste lets the terminal deliver
        // a paste as ONE event (handled in the entry
        // loop); the cursor is explicitly shown —
        // the entry's feedback is the mask glyphs
        // plus a live cursor at the entry position.
        let _ = crossterm::execute!(
            std::io::stderr(),
            crossterm::event::EnableBracketedPaste,
            crossterm::cursor::Show
        );
        let result = read_secret_key(label.chars().count());
        let paste_restored = crossterm::execute!(
            std::io::stderr(),
            crossterm::event::DisableBracketedPaste
        ).is_ok();
        let raw_restored = raw.restore();
        if raw_restored && paste_restored && prior != SecretSetup::RestorationUncertain {
            self.secret_setup = SecretSetup::ReaderRetained;
        }
        eprintln!();
        result
    }

    fn secret_setup(&self) -> SecretSetup {
        self.secret_setup
    }

    fn confirm(&mut self, label: &str) -> bool {
        if !self.interactive {
            return false;
        }
        match self.read_line(label) {
            Some(text) => text.trim().eq_ignore_ascii_case("y"),
            None => false,
        }
    }
}

struct SecretRawMode {
    active: bool,
    #[cfg(windows)]
    input: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    mode: u32,
}

impl SecretRawMode {
    fn enter() -> Option<Self> {
        #[cfg(windows)]
        let (input, mode) = {
            use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE};
            let mut mode = 0;
            // SAFETY: the standard handle is borrowed and mode is writable.
            let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
            if unsafe { GetConsoleMode(input, &mut mode) } == 0 {
                return None;
            }
            (input, mode)
        };
        crossterm::terminal::enable_raw_mode().ok()?;
        Some(Self {
            active: true,
            #[cfg(windows)]
            input,
            #[cfg(windows)]
            mode,
        })
    }

    fn restore(&mut self) -> bool {
        if !self.active {
            return true;
        }
        #[cfg(windows)]
        let restored = {
            use windows_sys::Win32::System::Console::SetConsoleMode;
            // SAFETY: input is the same borrowed console handle used at entry.
            // Crossterm's Windows disable only sets three bits, so restore the
            // complete saved mode instead.
            unsafe { SetConsoleMode(self.input, self.mode) != 0 }
        };
        #[cfg(not(windows))]
        let restored = crossterm::terminal::disable_raw_mode().is_ok();
        self.active = !restored;
        restored
    }
}

impl Drop for SecretRawMode {
    fn drop(&mut self) {
        self.restore();
    }
}

/// One input event for the masked entry, in the
/// component's own terms (translated from
/// crossterm events by `read_secret_key`, driven
/// directly under test).
pub(super) enum SecretEvent {
    Char(char),
    /// A bracketed paste: the whole pasted string
    /// in one event.
    Paste(String),
    Backspace,
    Enter,
    Cancel,
}

/// What one fed event did to the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SecretStep {
    Pending,
    Done,
    Cancelled,
}

/// The masked key entry's state (A8e follow-up,
/// Jojo's hands-on report): the value accumulates
/// here and is NEVER rendered — what is rendered
/// is one mask glyph per character, so typing and
/// pasting produce visible feedback (the mask
/// grows, the cursor sits after the last glyph)
/// while the key itself stays off the screen.
/// Control characters cannot enter the value:
/// a credential cannot hold them (the store path
/// refuses them), and a paste's line breaks must
/// not smuggle extra lines into the entry.
pub(super) struct SecretEntry {
    value: String,
}

impl SecretEntry {
pub(super)     fn new() -> SecretEntry {
        SecretEntry { value: String::new() }
    }

pub(super)     fn feed(&mut self, event: SecretEvent) -> SecretStep {
        match event {
            SecretEvent::Char(c) => {
                if !c.is_control() {
                    self.value.push(c);
                }
                SecretStep::Pending
            }
            SecretEvent::Paste(text) => {
                for c in text.chars() {
                    if !c.is_control() {
                        self.value.push(c);
                    }
                }
                SecretStep::Pending
            }
            SecretEvent::Backspace => {
                self.value.pop();
                SecretStep::Pending
            }
            SecretEvent::Enter => SecretStep::Done,
            SecretEvent::Cancel => SecretStep::Cancelled,
        }
    }

    /// The rendered form: one mask glyph per
    /// character in the value, and nothing else —
    /// the value never appears in it.
pub(super)     fn mask(&self) -> String {
        "•".repeat(self.value.chars().count())
    }

pub(super)     fn take(self) -> String {
        self.value
    }
}

/// Draw the entry at its position (just past the
/// caller's label): the mask glyphs, the rest of
/// the line cleared (a backspace leaves no stale
/// glyph), and the cursor shown — printing the
/// mask leaves the cursor immediately after the
/// last glyph, at the entry position.
fn draw_secret_entry(entry: &SecretEntry, label_columns: usize) {
    use crossterm::terminal::{Clear, ClearType};
    let _ = crossterm::execute!(
        std::io::stderr(),
        crossterm::cursor::MoveToColumn(label_columns as u16),
        crossterm::style::Print(entry.mask()),
        Clear(ClearType::UntilNewLine),
        crossterm::cursor::Show
    );
}

/// Read one masked line under raw mode, rendering
/// the entry's mask as it grows. The root cause
/// this replaces (A8e follow-up record): the old
/// loop matched only `Event::Key` and echoed
/// NOTHING — no mask, no cursor movement — so
/// typed input was invisible, and a paste the
/// terminal delivered as a single `Event::Paste`
/// (or a burst the user could not see landing)
/// looked exactly like a dead prompt, "not even a
/// blink cursor". Bracketed paste is now enabled
/// by the caller and `Event::Paste` feeds the
/// entry whole; a paste that arrives as ordinary
/// key events still registers char by char.
fn read_secret_key(label_columns: usize) -> Option<String> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    let mut entry = SecretEntry::new();
    draw_secret_entry(&entry, label_columns);
    loop {
        let event = match event::read() {
            Ok(Event::Key(key)) => {
                if key.kind == KeyEventKind::Release {
                    continue;
                }
                match key.code {
                    KeyCode::Enter => SecretEvent::Enter,
                    KeyCode::Esc => SecretEvent::Cancel,
                    KeyCode::Backspace => SecretEvent::Backspace,
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        SecretEvent::Cancel
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        SecretEvent::Char(c)
                    }
                    _ => continue,
                }
            }
            Ok(Event::Paste(text)) => SecretEvent::Paste(text),
            Ok(_) => continue,
            Err(_) => return None,
        };
        match entry.feed(event) {
            SecretStep::Pending => draw_secret_entry(&entry, label_columns),
            SecretStep::Done => return Some(entry.take()),
            SecretStep::Cancelled => return None,
        }
    }
}

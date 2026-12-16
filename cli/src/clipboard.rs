#[cfg(not(windows))]
use std::io::Write;

#[cfg(windows)]
use std::time::Duration;

use super::prompt::Prompt;

// ---- Clipboard copy for `-c` (A8h follow-ups 2+3) -
//
// After a successful `-c`, the cleaned command is
// ALSO copied to the clipboard, so the user can
// paste it at their prompt instead of re-typing or
// mouse-copying it. The mechanism is the platform's
// own, behind the prompt seam, and the seam reports
// whether the copy succeeded:
//
// - Windows (follow-up 3): the Win32 clipboard API
//   directly (`windows_set_clipboard_text` below).
//   Follow-up 2 shipped OSC 52 everywhere, and
//   Jojo's hands-on found its structural limit on
//   Windows: mintty (Git Bash) gates remote
//   clipboard writes behind its own setting
//   (default off), so the sequence was emitted, the
//   note claimed the copy, and the clipboard never
//   changed — OSC 52 is fire-and-forget and cannot
//   tell. The API call either sets the clipboard
//   or says it didn't, so on Windows the success
//   note is printed only when the copy landed.
// - Everywhere else (follow-up 2, unchanged): an
//   OSC 52 sequence on stderr — the mechanism the
//   editor uses for its panel and edit-selection
//   copies (tui/src/clipboard.rs), framed byte for
//   byte the same. There the seam's success means
//   the sequence was emitted, nothing more; a
//   terminal that ignores OSC 52 (or gates it
//   behind a setting) simply keeps the
//   pre-follow-up behaviour, with the command
//   still on stdout.
//
// The success semantics therefore differ by
// platform — confirmed on Windows, emitted
// elsewhere — stated plainly rather than papered
// over. The encoder below is a small duplicate of
// the editor's, deliberately: gev-cli does not
// depend on the editor crate (the lightweight
// boundary), and gev-ai hosts no such helper. It
// compiles only where OSC 52 is the mechanism.

#[cfg(not(windows))]
const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encode bytes as standard base64, including
/// padding — the editor's encoder, mirrored.
#[cfg(not(windows))]
fn base64_encode(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        encoded.push(BASE64_ALPHABET[(triple >> 18) as usize & 0x3f] as char);
        encoded.push(BASE64_ALPHABET[(triple >> 12) as usize & 0x3f] as char);
        encoded.push(if chunk.len() > 1 {
            BASE64_ALPHABET[(triple >> 6) as usize & 0x3f] as char
        } else {
            '='
        });
        encoded.push(if chunk.len() > 2 {
            BASE64_ALPHABET[triple as usize & 0x3f] as char
        } else {
            '='
        });
    }
    encoded
}

/// Build the OSC 52 clipboard sequence for `text`.
#[cfg(not(windows))]
pub(super) fn osc52_sequence(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64_encode(text.as_bytes()))
}

/// The platform's clipboard copy, behind one
/// function (the parent-detection shape: cfg
/// variants, one contract). Returns whether the
/// copy succeeded — on Windows, that the API set
/// the clipboard; elsewhere, that the OSC 52
/// sequence was written to stderr, emission being
/// the only success that mechanism can report.
#[cfg(windows)]
pub(super) fn platform_clipboard_copy(text: &str) -> bool {
    windows_set_clipboard_text(text)
}

/// The platform's clipboard copy: the OSC 52
/// sequence on stderr, never on stdout, so stdout
/// stays exactly the command even on a terminal.
#[cfg(not(windows))]
pub(super) fn platform_clipboard_copy(text: &str) -> bool {
    let sequence = osc52_sequence(text);
    std::io::stderr().write_all(sequence.as_bytes()).is_ok()
        && std::io::stderr().flush().is_ok()
}

/// Set the Windows clipboard's text through the
/// Win32 clipboard API, per its contract: open,
/// empty, hand over ONE moveable global block
/// holding the text as UTF-16 with its
/// terminating NUL under CF_UNICODETEXT, close on
/// every path. A successful SetClipboardData
/// transfers the block's ownership to the system
/// (it must NOT be freed here); a failed one
/// leaves the block ours to free. OpenClipboard
/// fails while another process holds the
/// clipboard open, so the open carries a small
/// bounded retry — 5 attempts, 50 ms apart, is
/// the whole policy.
#[cfg(windows)]
fn windows_set_clipboard_text(text: &str) -> bool {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    // CF_UNICODETEXT (13): UTF-16, NUL-terminated.
    // (windows-sys types the named constant under
    // Ole as a u16 format id, while SetClipboardData
    // takes the plain u32 — the value is named here
    // rather than pulling the Ole surface for it.)
    const CF_UNICODETEXT: u32 = 13;
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = units.len() * std::mem::size_of::<u16>();

    unsafe {
        let mut opened = false;
        for attempt in 0..5 {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                opened = true;
                break;
            }
            if attempt < 4 {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        if !opened {
            return false;
        }
        let result = (|| {
            if EmptyClipboard() == 0 {
                return false;
            }
            let block = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if block.is_null() {
                return false;
            }
            let locked = GlobalLock(block);
            if locked.is_null() {
                GlobalFree(block);
                return false;
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), locked as *mut u16, units.len());
            GlobalUnlock(block);
            if SetClipboardData(CF_UNICODETEXT, block).is_null() {
                GlobalFree(block);
                return false;
            }
            true
        })();
        CloseClipboard();
        result
    }
}

/// Copy the generated command to the clipboard,
/// through the prompt seam, and report the
/// outcome honestly: the success note appears
/// only when the seam reports the copy landed;
/// on failure a distinct note says so, and the
/// run still exits 0 — the command itself is
/// already on stdout and the copy is an adjunct.
/// Only over the real terminal: a pipe, a file
/// redirect or captured output attempts nothing,
/// notes nothing, and stdout stays exactly the
/// command. `-c` only: no other flow calls this.
pub(super) fn copy_command_to_clipboard(prompt: &mut dyn Prompt, text: &str) {
    if !prompt.is_terminal() {
        return;
    }
    if prompt.copy_to_clipboard(text) {
        prompt.note("gev: copied to clipboard");
    } else {
        prompt.note("gev: could not copy to clipboard — the command is printed above");
    }
}

use std::io::{self, Write};

use crossterm::cursor::MoveTo;
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::terminal::{self, ClearType};
use crossterm::ExecutableCommand;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};

use super::{render::draw, Model};

/// Scroll the whole terminal up by `n` lines (content moves into
/// the scrollback), to make room for a taller region.
fn scroll_terminal_up(out: &mut impl Write, n: u16) -> io::Result<()> {
    if n > 0 {
        out.execute(terminal::ScrollUp(n))?;
    }
    Ok(())
}

/// Adapt the viewport rectangle to the height the content wants:
/// grow (scrolling the terminal up when the region would run past
/// the bottom) or shrink (clearing the stale tail rows below the
/// new, shorter region).
fn adapt_height(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    model: &mut Model,
) -> io::Result<()> {
    let desired = model.desired_height();
    let cur = model.area;
    if desired == cur.height {
        return Ok(());
    }
    let (tw, th) = model.term_size;
    let mut out = io::stdout();
    if desired < cur.height {
        let area = Rect::new(cur.x, cur.y, tw, desired);
        terminal.resize(area)?;
        // The rows the taller region used to occupy, below the
        // new region, still hold the old frame's tail: clear them.
        out.execute(MoveTo(0, cur.y + desired))?;
        out.execute(terminal::Clear(ClearType::FromCursorDown))?;
        model.area = area;
    } else {
        let mut top = cur.y;
        if top + desired > th {
            let n = top + desired - th;
            // Scroll from the bottom row so the whole screen
            // (including our region) moves up by n.
            out.execute(MoveTo(0, th - 1))?;
            scroll_terminal_up(&mut out, n)?;
            top -= n;
        }
        let area = Rect::new(cur.x, top, tw, desired);
        terminal.resize(area)?;
        model.area = area;
    }
    Ok(())
}

/// Restores the terminal on drop: mouse capture off, raw mode
/// off, cursor visible. Idempotent — safe to run after an explicit
/// restore as well.
struct RestoreGuard;

impl Drop for RestoreGuard {
    fn drop(&mut self) {
        let mut out = io::stdout();
        let _ = out.execute(event::DisableMouseCapture);
        let _ = out.execute(crossterm::cursor::Show);
        let _ = terminal::disable_raw_mode();
    }
}

/// Run the viewer until the user quits. The terminal is restored
/// on every exit path (quit, error, panic — the panic hook is
/// installed by `main`).
pub fn run(mut model: Model) -> io::Result<()> {
    terminal::enable_raw_mode()?;
    let _guard = RestoreGuard;
    let mut out = io::stdout();
    out.execute(event::EnableMouseCapture)?;

    let (tw, th) = terminal::size()?;
    model.term_size = (tw, th);
    // Rebuild with the real terminal width known: an edit
    // session (a create session opens in one) soft-wraps
    // its buffer against it.
    model.rebuild();
    // Anchor the region at the cursor row (where the shell prompt
    // line is), as an inline viewport would.
    let (_, cy) = crossterm::cursor::position().unwrap_or((0, th.saturating_sub(1)));
    let h0 = model.desired_height();
    let mut top = cy;
    if top + h0 > th {
        let n = top + h0 - th;
        out.execute(MoveTo(0, th - 1))?;
        scroll_terminal_up(&mut out, n)?;
        top -= n;
    }
    let area = Rect::new(0, top, tw, h0);
    model.area = area;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fixed(area),
        },
    )?;
    terminal.hide_cursor()?;

    let result = event_loop(&mut terminal, &mut model);

    // Leave the final frame in place and put the cursor on the
    // first row below it, so the shell prompt returns underneath
    // the outline.
    let bottom = model.area.bottom();
    let mut out = io::stdout();
    if bottom >= model.term_size.1 && model.term_size.1 > 0 {
        let _ = out.execute(MoveTo(0, model.term_size.1 - 1));
        let _ = write!(out, "\r\n");
        let _ = out.flush();
    } else {
        let _ = out.execute(MoveTo(0, bottom));
    }
    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    model: &mut Model,
) -> io::Result<()> {
    loop {
        // AI stream events are drained every iteration,
        // so tokens land even while the user is typing
        // in the panel. Repository metadata is collected
        // on a worker thread; poll it here too (never
        // blocking input and never running Git on render).
        model.poll_ai_events();
        model.poll_repo_metadata();
        adapt_height(terminal, model)?;
        terminal.draw(|f| draw(f, model))?;
        // OSC 52 clipboard output (item 4) is emitted only
        // here: after `draw` has completed (ratatui flushes
        // the frame before returning), on the same stdout,
        // and flushed before any further event handling.
        // A key handler therefore can never interleave the
        // sequence with frame output.
        if let Some(sequence) = model.take_clipboard_osc52() {
            let mut out = io::stdout();
            out.write_all(sequence.as_bytes())?;
            out.flush()?;
        }
        // Debounced live re-highlighting (Step 1.5) and
        // theme live reload (theme switcher stage 2) share
        // one poll: block on `poll` with `poll_wait` — the
        // sooner of the re-highlight deadline and the
        // theme poll tick — instead of the indefinite
        // `read`. A timeout runs whichever work is due and
        // redraws; an event that arrives first is handled
        // normally and the waits are recomputed at the top
        // of the loop. No busy-waiting: the timeout exists
        // only as this single bounded wait.
        if !event::poll(model.poll_wait())? {
            model.refresh_rehighlight_if_due();
            model.poll_theme_file();
            model.poll_ai_events();
            model.poll_repo_metadata();
            // A state write that lost its lock race
            // retries on this same cadence (A6c-2) —
            // no separate timer.
            model.poll_state_pending();
            continue;
        }
        match event::read()? {
            Event::Key(key) => {
                if key.kind == KeyEventKind::Release {
                    continue;
                }
                if model.handle_key(key) {
                    // Normal exit: pending state gets
                    // its bounded final attempt; a
                    // disclosure it raises is drawn
                    // once, so the final frame (which
                    // stays on screen) carries it.
                    if model.flush_state_on_exit() {
                        let _ = terminal.draw(|f| draw(f, model));
                    }
                    return Ok(());
                }
            }
            Event::Paste(text) => model.handle_paste(&text),
            Event::Mouse(m) => model.handle_mouse(m),
            Event::Resize(w, h) => {
                model.term_size = (w, h);
                // The wrap segmentation depends on the
                // terminal width: rebuild (edit mode
                // re-wraps; view rows are width-independent
                // and come back identical), then keep the
                // selection — in edit mode, the cursor's
                // display row — on screen.
                model.rebuild();
                model.ensure_selected_visible();
                // Clamp the region into the new terminal size; the
                // height re-adapts at the top of the loop.
                let mut area = model.area;
                area.width = w;
                if area.height > h {
                    area.height = h.max(1);
                }
                if area.bottom() > h {
                    area.y = h.saturating_sub(area.height);
                }
                if area != model.area {
                    terminal.resize(area)?;
                    model.area = area;
                }
            }
            _ => {}
        }
    }
}

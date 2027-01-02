use super::*;
use super::ai_panel::{AiEntry, DropItem, SettingsState};
use super::render::draw;
use crate::ai;
use crate::ailog;
use crate::model::RowKind;
use crate::outline::{finish, outline_loaded};
use crate::state::PersistedState;
use rrg::model::{Section, Stats, Tier};
use std::sync::Arc;

mod ai_chat;
mod ai_drafts;
mod ai_selection;
mod ai_stream;
mod chrome;
mod commands;
mod editing;
mod find;
mod mouse_clipboard;
mod navigation;
mod provider_config;
mod provider_forms;
mod provider_state;
mod repository;
mod settings;
mod shortcuts;
mod theme_state;

fn loaded_for(display: &str, source: &str) -> outline::Loaded {
    let profiles = rrg::tier2::LazyProfiles::new(None);
    let (outline, lines) = outline_loaded(display, source.as_bytes(), source, &profiles);
    finish(outline, lines)
}

/// A temp dir holding (once written) a state file
/// for the persistence tests; returns (dir, state
/// path).
fn state_home(tag: &str) -> (gev_ai::temp::TestDir, std::path::PathBuf) {
    let dir = gev_ai::temp::TestDir::new(&format!("gev-state-{tag}"));
    let path = dir.join("state.toml");
    (dir, path)
}

/// A Python file whose comments form three sections,
/// with one code line before the first of them (a root
/// gap line in either view).
const COMMENT_RICH_PY: &str =
    "import os\n# Alpha section\nx = 1\n# Beta section\ny = 2\n# Gamma section\nz = 3\n";

// ----- arrow-key folding: ← / → from any row -----

/// A three-level nest, each section with body lines of
/// its own: a (1–9) owns lines 2 and 9, b (3–8) owns 4
/// and 8, c (5–7) owns 6 and 7.
fn nested_model() -> Model {
    let src = "fn a() {\n    stmt_a;\n    fn b() {\n        stmt_b;\n        fn c() {\n            stmt_c;\n        }\n    }\n}\n";
    let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
    let c = Section::new("fn", "fn c() {", 5, 7);
    let mut b = Section::new("fn", "fn b() {", 3, 8);
    b.children = vec![c];
    let mut a = Section::new("fn", "fn a() {", 1, 9);
    a.children = vec![b];
    let sections = vec![a];
    let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
    let outline = FileOutline {
        path: "nested.rs".to_string(),
        lang: "rust".to_string(),
        total_lines: lines.len(),
        tier: Tier::Generic,
        hash: String::new(),
        sections,
        stats,
        fallback_reason: None,
        lang_unknown: false,
    };
    Model::new(finish(outline, lines))
}

fn press(m: &mut Model, code: KeyCode) {
    let quit = m.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    assert!(!quit, "{code:?} must not quit");
}

fn expand(m: &mut Model, head: &[usize]) {
    m.expanded.insert(head.to_vec());
    m.rebuild();
}

fn select_section(m: &mut Model, head: &[usize]) {
    m.selected = m
        .rows
        .iter()
        .position(|r| matches!(&r.kind, RowKind::Section { head: h, .. } if h.as_slice() == head))
        .expect("section row is visible");
}

fn select_body(m: &mut Model, line_no: usize) {
    m.selected = m
        .rows
        .iter()
        .position(|r| matches!(&r.kind, RowKind::Body { line_no: n, .. } if *n == line_no))
        .expect("body row is visible");
}

fn selected_section_head(m: &Model) -> Option<Path> {
    match &m.rows[m.selected].kind {
        RowKind::Section { head, .. } => Some(head.clone()),
        _ => None,
    }
}

/// Two top-level sections with a one-blank-line gap
/// (line 4) between them: the truthful root view is
/// header, a's title, the numbered line-4 root row, b's
/// title.
fn two_root_model() -> Model {
    let src = "fn a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n";
    let lines: Vec<String> = src.lines().map(|l| l.to_string()).collect();
    let sections = vec![
        Section::new("fn", "fn a() {", 1, 3),
        Section::new("fn", "fn b() {", 5, 7),
    ];
    let stats = Stats::compute(&[], &lines, 0, 0, Tier::Generic, 0, 0.0);
    let outline = FileOutline {
        path: "two.rs".to_string(),
        lang: "rust".to_string(),
        total_lines: lines.len(),
        tier: Tier::Generic,
        hash: String::new(),
        sections,
        stats,
        fallback_reason: None,
        lang_unknown: false,
    };
    Model::new(finish(outline, lines))
}

/// A model over a REAL temp file (Step 1 entry needs a
/// file backing: `raw` facts plus a writable path).
/// Returns the model and an RAII fixture path whose
/// directory is removed on drop.
struct FixtureFile {
    path: std::path::PathBuf,
    _dir: gev_ai::temp::TestDir,
}

impl FixtureFile {
    fn create(tag: &str, file_name: &str, source: &str) -> FixtureFile {
        let dir = gev_ai::temp::TestDir::new(&format!("gev-step1-{tag}"));
        let path = dir.join(file_name);
        std::fs::write(&path, source).expect("temp file writes");
        FixtureFile { path, _dir: dir }
    }
}

impl std::ops::Deref for FixtureFile {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.path
    }
}

impl AsRef<std::path::Path> for FixtureFile {
    fn as_ref(&self) -> &std::path::Path {
        &self.path
    }
}

impl AsRef<std::ffi::OsStr> for FixtureFile {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.path.as_os_str()
    }
}

fn temp_model(name: &str, source: &str) -> (Model, FixtureFile) {
    temp_model_ext(name, "rs", source)
}

fn temp_model_ext(name: &str, ext: &str, source: &str) -> (Model, FixtureFile) {
    let path = FixtureFile::create(name, &format!("{name}.{ext}"), source);
    let display = path.to_string_lossy().into_owned();
    let profiles = rrg::tier2::LazyProfiles::new(None);
    let loaded = match outline::process_file(&display, &profiles) {
        Ok(loaded) => loaded,
        Err(_) => panic!("temp file must outline"),
    };
    (Model::new(loaded), path)
}

const TWO_ROOT_SRC: &str = "fn a() {\n    x();\n}\n\nfn b() {\n    y();\n}\n";

// ----- Step 1 Stage 3: Ctrl+S save path -----

fn press_ctrl_s(m: &mut Model) {
    let quit = m.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(!quit, "Ctrl+S must not quit");
}

// ----- The undo checkpoint: Ctrl+Z / redo -----

fn press_ctrl_z(m: &mut Model) {
    let quit = m.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert!(!quit, "Ctrl+Z must not quit");
}

// ----- Step 2 Stage 1: create sessions -----

/// A create-session model for a path in a fresh temp
/// sub-directory that does not exist. Returns the model,
/// the target path (as given on the "command line"), and
/// the directory (the caller cleans it up).
fn create_model(name: &str, file_name: &str) -> (Model, std::path::PathBuf, gev_ai::temp::TestDir) {
    let dir = gev_ai::temp::TestDir::new(&format!("gev-step2-{name}"));
    let target = dir.join(file_name);
    assert!(!target.exists(), "create target must start absent");
    let display = target.to_string_lossy().into_owned();
    (
        Model::create_session(display, LoadedTheme::built_in(), false),
        target,
        dir,
    )
}

fn type_str(m: &mut Model, s: &str) {
    for c in s.chars() {
        press(m, KeyCode::Char(c));
    }
}

/// Type a string with `\n` as the Enter key (a line
/// split), so the buffer's per-line endings are the
/// editor's own — exactly what a user's typing produces.
fn type_text(m: &mut Model, s: &str) {
    for c in s.chars() {
        if c == '\n' {
            press(m, KeyCode::Enter);
        } else {
            press(m, KeyCode::Char(c));
        }
    }
}

// ----- view-mode clip marker (long-line Feature 2) -----

fn plain_row(text: &str, kind: RowKind) -> Row {
    Row {
        text: text.to_string(),
        kind,
        spans: Vec::new(),
        reversed: None,
        search: Vec::new(),
    }
}

// ----- Editing fine-tuning: Shift+arrow selection -----

fn press_shift(m: &mut Model, code: KeyCode) {
    let quit = m.handle_key(KeyEvent::new(code, KeyModifiers::SHIFT));
    assert!(!quit, "shift+{code:?} must not quit");
}

fn press_ctrl(m: &mut Model, code: KeyCode) {
    let quit = m.handle_key(KeyEvent::new(code, KeyModifiers::CONTROL));
    assert!(!quit, "ctrl+{code:?} must not quit");
}

fn press_ctrl_shift(m: &mut Model, code: KeyCode) {
    let quit = m.handle_key(KeyEvent::new(
        code,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ));
    assert!(!quit, "ctrl+shift+{code:?} must not quit");
}

// ----- Editing fine-tuning, item 3: mouse support -----

fn mouse(m: &mut Model, kind: MouseEventKind, column: u16, row: u16) {
    m.handle_mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    });
}

fn mouse_down(m: &mut Model, column: u16, row: u16) {
    mouse(m, MouseEventKind::Down(MouseButton::Left), column, row);
}

fn mouse_drag(m: &mut Model, column: u16, row: u16) {
    mouse(m, MouseEventKind::Drag(MouseButton::Left), column, row);
}

fn mouse_up(m: &mut Model, column: u16, row: u16) {
    mouse(m, MouseEventKind::Up(MouseButton::Left), column, row);
}

/// A chrome-off theme (border `none`, footer hints
/// off, no backgrounds): the pre-chrome-pass layout.
/// Tests that assert the old geometry run under it;
/// framed geometry has its own tests.
fn chrome_off_theme() -> LoadedTheme {
    crate::theme::load_from_str("[ui]\nborder = \"none\"\nfooter_hints = false\n", None)
}

/// Give the model a real viewport (the mouse handlers
/// read `area` / `term_size`): `w` columns at (0, `y`),
/// `h` rows tall. The pre-existing mouse tests were
/// written for the unframed layout, so this helper pins
/// the model to the chrome-off theme before rebuilding;
/// framed mouse tests set their viewport up themselves.
fn set_viewport(m: &mut Model, w: u16, h: u16, y: u16) {
    m.theme = chrome_off_theme().theme;
    m.term_size = (w, 42);
    m.area = Rect::new(0, y, w, h);
    m.rebuild();
}

/// `set_viewport` for the framed (default) theme: the
/// model keeps its built-in chrome.
fn set_viewport_framed(m: &mut Model, w: u16, h: u16, y: u16) {
    m.term_size = (w, 42);
    m.area = Rect::new(0, y, w, h);
    m.rebuild();
}

fn edit_cursor(m: &Model) -> (usize, usize) {
    let e = m.edit.as_ref().expect("in edit mode");
    (e.cursor_line, e.cursor_col)
}

fn draw_text(m: &mut Model, w: u16, h: u16) -> Vec<String> {
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("test terminal");
    terminal.draw(|f| draw(f, m)).expect("draw succeeds");
    let buffer = terminal.backend().buffer().clone();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

// ------------------------------------------------
// AI ask panel (see `crate::ai`, docs/tui/AI.md).
// ------------------------------------------------

/// The production client resolves proxies from the
/// environment (ureq's default config), which is
/// correct in use — but it makes every localhost
/// stub test depend on the machine's ambient
/// HTTP_PROXY / HTTPS_PROXY / ALL_PROXY (and
/// NO_PROXY) settings: with a proxy configured,
/// requests to the stub can be routed to it and
/// reset (seen on Windows as `os error 10054`).
/// Scrub the variables once per test process,
/// before the first stub request, so the stub tests
/// are independent of the ambient configuration.
/// Nothing else in this suite reads the proxy
/// variables, and production proxy support is
/// untouched — this only changes what the tests'
/// own client calls see. (No restore: re-setting
/// the variables mid-run could catch a sibling
/// test's in-flight request; the scrubbed state is
/// the one every stub test wants.)
fn scrub_proxy_env() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for var in [
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "NO_PROXY",
            "no_proxy",
        ] {
            std::env::remove_var(var);
        }
    });
}

/// A scripted stub chat server: one canned
/// response per connection, in order. Returns the
/// base URL to configure the panel with. Stub I/O
/// errors panic with context (in the server
/// thread, so the message lands in the test's
/// captured output): no test cancels a live
/// ai_stub stream, so a failed accept/read/write
/// is always a real failure worth diagnosing, not
/// noise to swallow.
fn ai_stub(responses: Vec<String>) -> String {
    use std::io::{Read, Write};
    scrub_proxy_env();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for resp in responses {
            let (mut stream, _) = listener
                .accept()
                .expect("ai stub: accepting a connection");
            // Read the request: headers, then the
            // body per Content-Length.
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut body_at = None;
            while body_at.is_none() {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(p) =
                            buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            body_at = Some(p + 4);
                        }
                    }
                    Err(e) => panic!("ai stub: reading the request head: {e}"),
                }
            }
            if let Some(at) = body_at {
                let head = String::from_utf8_lossy(&buf[..at]).to_string();
                let len: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse().ok())
                    })
                    .unwrap_or(0);
                while buf.len() < at + len {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        Err(e) => panic!("ai stub: reading the request body: {e}"),
                    }
                }
            }
            stream
                .write_all(resp.as_bytes())
                .expect("ai stub: writing the scripted response");
            stream.flush().expect("ai stub: flushing the response");
        }
    });
    format!("http://{addr}/v1")
}

/// An SSE response carrying the given content
/// chunks, then [DONE].
fn ai_sse(contents: &[&str]) -> String {
    let mut body = String::new();
    for c in contents {
        let event = serde_json::json!({"choices": [{"delta": {"content": c}}]});
        body.push_str(&format!("data: {event}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

/// A keyless config pointed at the stub. The
/// policy is the `full` baseline: the established
/// panel tests assert the original assembly; the
/// folded policy has its own tests
/// (`open_ai_folded`).
fn ai_test_config(base_url: &str) -> ai::AiConfig {
    ai::AiConfig {
        provider_name: "stub".to_string(),
        base_url: base_url.to_string(),
        model: "stub/model".to_string(),
        api_key_env: String::new(),
        auth: ai::AuthMethod::None,
        credential: String::new(),
        system_prompt_extra: String::new(),
        context_policy: ai::ContextPolicy::Full,
        context_window: None,
        temperature: None,
        shell_timeout_seconds: 300,
        turn_timeout_s: 0,
        recording: true,
        schedule_tool: gev_ai::schedule::DEFAULT_SCHEDULE_TOOL,
        edit_tool: true,
        edit_diff: Default::default(),
        markdown: true,
        quiet: false,
        agents_md: true,
        config_path: None,
        max_inline_output_bytes: gev_ai::client::DEFAULT_MAX_INLINE_OUTPUT_BYTES,
        max_inline_output_lines: gev_ai::client::DEFAULT_MAX_INLINE_OUTPUT_LINES,
        max_parallel_shell_calls: gev_ai::client::DEFAULT_MAX_PARALLEL_SHELL_CALLS,
        checkpoint_activation_percent: gev_ai::client::DEFAULT_CHECKPOINT_ACTIVATION_PERCENT,
        checkpoint_interval_rounds: gev_ai::client::DEFAULT_CHECKPOINT_INTERVAL_ROUNDS,
        collapse_trigger_percent: gev_ai::client::DEFAULT_COLLAPSE_TRIGGER_PERCENT,
        collapse_target_percent: gev_ai::client::DEFAULT_COLLAPSE_TARGET_PERCENT,
        collapse_protect_recent_segments: gev_ai::client::DEFAULT_COLLAPSE_PROTECT_RECENT_SEGMENTS,
        context_management: gev_ai::client::DEFAULT_CONTEXT_MANAGEMENT,
        intelligent_tool_result_trim: gev_ai::client::DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM,
        intelligent_tool_result_trim_threshold_bytes:
            gev_ai::client::DEFAULT_INTELLIGENT_TOOL_RESULT_TRIM_THRESHOLD_BYTES,
        intelligent_tool_result_trim_bypass_extensions: Vec::new(),
        intelligent_tool_result_trim_bypass_paths: Vec::new(),
        segment_retention: gev_ai::client::SegmentRetention::Keep,
        reasoning_lines: 0,
        reasoning_keep: false,
        turn_summary: true,
        session_active_time: false,
        session_active_time_rounds: 1,
        wall_clock_timestamp: false,
        wall_clock_timestamp_rounds: 1,
        textual_tool_calls_execute: false,
        sfx: false,
        log_dir: None,
        shell_env_allow: Vec::new(),
        profile_name: "default".to_string(),
        capabilities: ai::Capabilities::default(),
    }
}

/// Open the panel on `m` with the stub config and
/// the cursor's target, as `a` would after a
/// successful setup check.
fn open_ai(m: &mut Model, base_url: &str) {
    open_ai_with(m, base_url, ai::ContextPolicy::Full);
}

/// `open_ai` under the folded context policy.
fn open_ai_folded(m: &mut Model, base_url: &str) {
    open_ai_with(m, base_url, ai::ContextPolicy::Folded);
}

/// `open_ai` under the view context policy.
fn open_ai_view(m: &mut Model, base_url: &str) {
    open_ai_with(m, base_url, ai::ContextPolicy::View);
}

fn open_ai_with(m: &mut Model, base_url: &str, policy: ai::ContextPolicy) {
    let mut cfg = ai_test_config(base_url);
    cfg.context_policy = policy;
    m.ai.session.set_config(cfg);
    m.ai.providers = vec![ai::Provider {
        name: "stub".to_string(),
        base_url: base_url.to_string(),
        model: "stub/model".to_string(),
        api_key_env: String::new(),
        auth: ai::AuthMethod::None,
        credential: String::new(),
    }];
    m.ai.active_provider = 0;
    let (target, path) = m.ai_target();
    m.ai.target = Some(target);
    m.ai.target_path = path;
    m.ai.open = true;
}

/// Pump the event drain until the in-flight
/// request settles.
fn ai_wait_idle(m: &mut Model) {
    for _ in 0..500 {
        m.poll_ai_events();
        if !m.ai.streaming() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the AI request never finished");
}

fn ai_notices(m: &Model) -> Vec<String> {
    m.ai.entries
        .iter()
        .filter_map(|e| match e {
            AiEntry::Notice(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

fn ai_answers(m: &Model) -> Vec<String> {
    m.ai.entries
        .iter()
        .filter_map(|e| match e {
            AiEntry::Answer { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// `ai_stub`, but every request body the stub
/// receives is recorded (in order) for the
/// observability tests to compare against the
/// logged payload sidecars.
fn ai_stub_recording(
    responses: Vec<String>,
) -> (String, Arc<std::sync::Mutex<Vec<Vec<u8>>>>) {
    use std::io::{Read, Write};
    scrub_proxy_env();
    let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for resp in responses {
            let (mut stream, _) = listener
                .accept()
                .expect("ai recording stub: accepting a connection");
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut body_at = None;
            while body_at.is_none() {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            body_at = Some(p + 4);
                        }
                    }
                    Err(e) => {
                        panic!("ai recording stub: reading the request head: {e}")
                    }
                }
            }
            if let Some(at) = body_at {
                let head = String::from_utf8_lossy(&buf[..at]).to_string();
                let len: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse().ok())
                    })
                    .unwrap_or(0);
                while buf.len() < at + len {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        Err(e) => {
                            panic!("ai recording stub: reading the request body: {e}")
                        }
                    }
                }
                lock_unpoisoned(&seen).push(buf[at..at + len].to_vec());
            }
            stream
                .write_all(resp.as_bytes())
                .expect("ai recording stub: writing the scripted response");
            stream
                .flush()
                .expect("ai recording stub: flushing the response");
        }
    });
    (format!("http://{addr}/v1"), bodies)
}

/// An SSE response from raw `data:` payloads (for
/// responses carrying reasoning and usage chunks,
/// which `ai_sse` does not build).
fn ai_sse_events(events: &[&str]) -> String {
    let mut body = String::new();
    for e in events {
        body.push_str(&format!("data: {e}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

/// A temp HOME whose ai.toml points at `base_url`
/// (keyless), for the logging tests: the panel is
/// opened through the real `a` path so the config
/// (and the logger) resolve exactly as in use.
/// Returns (home, log_dir); the caller holds
/// HOME_LOCK and restores the env.
fn ai_log_home(base_url: &str) -> (gev_ai::temp::TestDir, PathBuf) {
    let dir = gev_ai::temp::TestDir::new(&format!("gev-ailog-{}", ailog::new_session_id()));
    let cfg_dir = dir.join(".config").join("gev");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(
        cfg_dir.join("ai.toml"),
        format!("base_url = \"{base_url}\"\napi_key_env = \"\"\nmodel = \"stub/model\"\ncontext_policy = \"full\"\n"),
    )
    .unwrap();
    let log_dir = dir.join("logs");
    (dir, log_dir)
}

fn read_log_events(session_dir: &std::path::Path) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(session_dir.join("events.jsonl")).unwrap();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn only_session_dir(log_dir: &std::path::Path) -> PathBuf {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(log_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(entries.len(), 1, "one session directory: {entries:?}");
    entries.remove(0)
}

/// A7f.2 W1 fixture: a temp HOME whose ai.toml
/// holds the given text; the state file starts as
/// `attach_text`; the model attaches state from
/// that file (its process-start slice). Returns
/// the home, the model (NOT yet opened), and the
/// state path — the test then rewrites the state
/// file (and ai.toml, via the home) as "process B"
/// before opening the panel.
fn a7f2_panel(
    tag: &str,
    ai_toml: &str,
    attach_text: &str,
) -> (ConfigHome, Model, std::path::PathBuf) {
    let home = ConfigHome::new(tag);
    home.write_ai_toml(ai_toml);
    let state_path = home.config_dir().join("state.toml");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    std::fs::write(&state_path, attach_text).unwrap();
    let mut m = two_root_model();
    m.attach_state(
        Some(state_path.clone()),
        crate::state::load_from_path(&state_path),
        false,
    );
    (home, m, state_path)
}

// ---- A8d (W2): the send-time freshness gate -----
//
// The panel opens under Alpha (resolved and
// installed through the real open path, state
// attached); process B then changes the files;
// the next Enter must refuse through the gate
// with ZERO requests reaching the recording stub,
// a notice naming what changed, and — where the
// fresh truth installs — the session's config
// reflecting it afterwards. The stub is the
// blocking recording fixture: every request body
// it receives is captured, so "zero requests" is
// an assertion over its record, not an absence of
// evidence.

/// Alpha at the recording stub plus a Beta entry,
/// as one ai.toml text.
fn a8d_toml(url: &str) -> String {
    format!(
        "[[providers]]\nname = \"Alpha\"\nbase_url = \"{url}\"\nmodel = \"a/1\"\napi_key_env = \"\"\n\n[[providers]]\nname = \"Beta\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"b/1\"\napi_key_env = \"\"\n"
    )
}

/// Type the question and press Enter.
fn a8d_send(m: &mut Model) {
    m.ai.input = "What does a do?".to_string();
    m.ai.input_cursor = m.ai.input.chars().count();
    press(m, KeyCode::Enter);
}

/// The A6g step-4 fixture: a temp HOME whose
/// ai.toml holds the given providers, with the
/// state path attached (management paths live).
/// The caller holds HOME_LOCK.
fn a6g_ops_home(tag: &str, ai_toml: &str) -> (ConfigHome, Model) {
    let home = ConfigHome::new(tag);
    home.write_ai_toml(ai_toml);
    let mut m = two_root_model();
    m.attach_state(
        Some(home.config_dir().join("state.toml")),
        PersistedState::default(),
        false,
    );
    m.open_ai_panel();
    assert!(m.ai.open, "the panel opened");
    (home, m)
}

/// Tests that point $HOME at a temp directory hold
/// this lock for their whole body: HOME is
/// process-global and the test threads run in
/// parallel, so two such tests must never overlap.
static HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Lock a test mutex, recovering the guard when a
/// previous holder panicked while holding it. The
/// shared locks in this suite guard only test
/// scaffolding (the HOME discipline, recorded stub
/// bodies), so a poisoned lock must not cascade the
/// original failure into every later test as a
/// PoisonError — that inflation is what turned a
/// handful of real Windows failures into ~30. The
/// first failure is the one that matters; this keeps
/// it visible.
fn lock_unpoisoned<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Sets (or removes) an env var and restores its
/// previous value on drop — including when the test
/// panics, so a failing test cannot leak a temp
/// HOME or log dir into later tests. Tests that
/// deliberately restore early (right after the
/// panel has read the env) drop the guard at that
/// point; the guarded period is otherwise the
/// caller's whole scope.
struct EnvRestore {
    name: &'static str,
    old: Option<std::ffi::OsString>,
}

impl EnvRestore {
    fn set(name: &'static str, value: &std::ffi::OsStr) -> EnvRestore {
        let old = std::env::var_os(name);
        std::env::set_var(name, value);
        EnvRestore { name, old }
    }

    fn remove(name: &'static str) -> EnvRestore {
        let old = std::env::var_os(name);
        std::env::remove_var(name);
        EnvRestore { name, old }
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        match &self.old {
            Some(v) => std::env::set_var(self.name, v),
            None => std::env::remove_var(self.name),
        }
    }
}

fn stub_models() -> Vec<ai::ModelInfo> {
    vec![
        ai::ModelInfo {
            id: "vendor/alpha".to_string(),
            context_length: Some(262_144),
            vision: None,
            tools: None,
            free: false,
        },
        ai::ModelInfo {
            id: "vendor/free-one:free".to_string(),
            context_length: Some(128_000),
            vision: None,
            tools: None,
            free: true,
        },
        ai::ModelInfo {
            id: "other/beta".to_string(),
            context_length: None,
            vision: None,
            tools: None,
            free: false,
        },
    ]
}

/// Drive the add-provider form: open the dropdown,
/// choose "+ add provider…" (which opens the preset
/// menu, follow-up 4), choose "Custom…", and fill
/// in the reduced form (Name + Base URL + Auth —
/// no model: that is picked afterwards in the
/// model dropdown). The method the legacy
/// arguments mean: a non-empty `env` is an Env
/// provider naming that variable; an empty one is
/// a None (keyless) provider. (Stored — the
/// form's own default — has its own dedicated
/// tests.)
fn form_add_provider(m: &mut Model, name: &str, base_url: &str, env: &str) {
    press_ctrl(m, KeyCode::Char('p'));
    // The add row sits right after the providers.
    let providers = m.ai.providers.len();
    for _ in 0..providers {
        press(m, KeyCode::Down);
    }
    press(m, KeyCode::Enter);
    // The preset menu: walk to "Custom…" wherever
    // it sits (presets already set up are hidden,
    // so its row moves).
    let items = m.dropdown_items();
    let custom_pos = items
        .iter()
        .position(|i| *i == DropItem::CustomAdd)
        .expect("the preset menu always offers Custom…");
    for _ in 0..custom_pos {
        press(m, KeyCode::Down);
    }
    press(m, KeyCode::Enter);
    assert!(m.ai.form.is_some(), "the form opened");
    let type_text = |m: &mut Model, text: &str| {
        for c in text.chars() {
            press(m, KeyCode::Char(c));
        }
    };
    type_text(m, name);
    press(m, KeyCode::Tab);
    type_text(m, base_url);
    press(m, KeyCode::Tab);
    // Follow-up 5's order: the API-key row sits
    // between Base URL and Auth under the Stored
    // default — step over it (left empty here).
    press(m, KeyCode::Tab);
    // Auth row: Stored is the default. Env is one
    // cycle, None is two. Enter on the last row
    // (Auth, or the Env row under Env) confirms.
    if env.is_empty() {
        press(m, KeyCode::Right);
        press(m, KeyCode::Right);
        press(m, KeyCode::Enter);
    } else {
        press(m, KeyCode::Right);
        press(m, KeyCode::Tab);
        type_text(m, env);
        press(m, KeyCode::Enter);
    }
}

// ------------------------------------------------
// A6a characterization: provider management — the
// panel merge, the ai_apply_provider ≡ resolve()
// equivalence, state writes through the panel, and
// the add-provider form's validation. These tests
// pin the behavior of the code the A6 programme
// moves. The one divergence A6a found (the
// padded-override cell) was corrected in A6b with
// Jojo's approval; its test now pins the unified
// behavior and records the history there.
// ------------------------------------------------

/// A6a: open the REAL panel (`open_ai_panel`)
/// against a temp HOME whose ai.toml is `ai_toml`
/// (None: no file — the template is created on open
/// and loads as the built-in defaults), with `state`
/// installed as the model's AI slice. The caller
/// holds HOME_LOCK for the whole test, as every
/// $HOME-pointing test does. Returns the home (it
/// keeps HOME pointed and the dir alive) and the
/// opened model.
fn a6a_open_panel(
    tag: &str,
    ai_toml: Option<&str>,
    state: &gev_ai::aistate::AiSlice,
) -> (ConfigHome, Model) {
    let home = ConfigHome::new(tag);
    if let Some(text) = ai_toml {
        home.write_ai_toml(text);
    }
    // Logging stays off for these pins regardless of
    // the ambient environment: the merge and the
    // resolution are what is being characterized.
    let _log_env = EnvRestore::remove("GEV_AI_LOG_DIR");
    let state_path = home.config_dir().join("state.toml");
    std::fs::create_dir_all(home.config_dir()).unwrap();
    let mut ops = Vec::new();
    if state.provider.is_some() {
        ops.push(gev_ai::aistate::AiStateOp::SetAiProvider(
            state.provider.clone(),
        ));
    }
    for (provider, model) in &state.models {
        ops.push(gev_ai::aistate::AiStateOp::SetAiModel {
            provider: provider.clone(),
            model: model.clone(),
        });
    }
    if !state.providers.is_empty() {
        ops.push(gev_ai::aistate::AiStateOp::SetAiProviders(
            state.providers.clone(),
        ));
    }
    if !state.blocked.is_empty() {
        ops.push(gev_ai::aistate::AiStateOp::SetAiBlocked(
            state.blocked.clone(),
        ));
    }
    if !ops.is_empty() {
        let _ = gev_ai::aistate::transact_state(
            &state_path,
            &gev_ai::persist::TransactOpts::default(),
            &ops,
        );
    }
    let mut m = two_root_model();
    m.attach_state(Some(state_path.clone()), PersistedState::default(), false);
    m.state_ai = state.clone();
    m.open_ai_panel();
    assert!(m.ai.open, "the panel opened");
    (home, m)
}

const A6A_TWO_PROVIDERS: &str = "provider = \"Beta\"\n\
[[providers]]\nname = \"Alpha\"\nbase_url = \"https://alpha.example/v1\"\napi_key_env = \"GEV_A6A_ALPHA_KEY\"\nmodel = \"alpha/m1\"\n\
[[providers]]\nname = \"Beta\"\nbase_url = \"https://beta.example/v1\"\nmodel = \"beta/m2\"\n";

/// Drag-select rendered rows `y0..=y1` of the
/// outline (a two-root-style chrome-off viewport).
fn drag_rows(m: &mut Model, y0: u16, y1: u16) {
    mouse_down(m, 1, y0);
    mouse_drag(m, 12, y1);
    mouse_up(m, 12, y1);
    assert!(m.selection.is_some(), "the drag selected");
}

/// Point HOME at a temp dir whose gev ai.toml names
/// a keyless stub provider, so pressing `a` opens
/// the panel against the stub. Restores HOME and
/// removes the dir on drop; pair with HOME_LOCK.
struct TempAiHome {
    dir: gev_ai::temp::TestDir,
    old_home: Option<std::ffi::OsString>,
}

impl TempAiHome {
    fn new(url: &str) -> TempAiHome {
        TempAiHome::with_policy(url, "full")
    }

    /// A home whose ai.toml selects the folded
    /// context policy (the established homes pin
    /// the `full` baseline).
    fn folded(url: &str) -> TempAiHome {
        TempAiHome::with_policy(url, "folded")
    }

    /// A home whose ai.toml selects the view
    /// context policy.
    fn view(url: &str) -> TempAiHome {
        TempAiHome::with_policy(url, "view")
    }

    fn with_policy(url: &str, policy: &str) -> TempAiHome {
        let dir = gev_ai::temp::TestDir::new("gev-ai-selhome");
        let cfg_dir = dir.join(".config").join("gev");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        std::fs::write(
            cfg_dir.join("ai.toml"),
            format!(
                "base_url = \"{url}\"\nmodel = \"stub/model\"\napi_key_env = \"\"\ncontext_policy = \"{policy}\"\n"
            ),
        )
        .unwrap();
        let old_home = std::env::var_os("HOME");
        std::env::set_var("HOME", &dir);
        TempAiHome { dir, old_home }
    }
}

impl Drop for TempAiHome {
    fn drop(&mut self) {
        match &self.old_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A temp HOME for the A2 config-loading
/// characterization tests: the directory starts
/// empty; the test writes (or doesn't) its own
/// `.config/gev/ai.toml`. Hold `HOME_LOCK` for the
/// whole test, like every $HOME-pointing test.
struct ConfigHome {
    dir: gev_ai::temp::TestDir,
    old_home: Option<std::ffi::OsString>,
}

impl ConfigHome {
    fn new(tag: &str) -> ConfigHome {
        let dir = gev_ai::temp::TestDir::new(&format!("gev-a2-config-{tag}"));
        let old_home = std::env::var_os("HOME");
        std::env::set_var("HOME", &dir);
        ConfigHome { dir, old_home }
    }

    fn config_dir(&self) -> std::path::PathBuf {
        self.dir.join(".config").join("gev")
    }

    fn ai_toml_path(&self) -> std::path::PathBuf {
        self.config_dir().join("ai.toml")
    }

    fn write_ai_toml(&self, text: &str) {
        std::fs::create_dir_all(self.config_dir()).unwrap();
        std::fs::write(self.ai_toml_path(), text).unwrap();
    }
}

impl Drop for ConfigHome {
    fn drop(&mut self) {
        match &self.old_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ------------------------------------------------
// Panel-selection fix: while the panel is open
// (and no turn has been sent) its target follows
// the outline selection, and a click on a section
// title's text selects the section.
// ------------------------------------------------

/// Click (press + release, no drag) at a cell.
fn click_at(m: &mut Model, column: u16, row: u16) {
    mouse_down(m, column, row);
    mouse_up(m, column, row);
}

// ------------------------------------------------
// A5a lifecycle characterization (rrg-a5-plan.md
// §6). These tests pin the CURRENT conversation /
// request lifecycle — cancel shapes, the SHELL
// state machine, the error arm, the disconnect
// arm — against the unmodified implementation, so
// the A5 extraction stages can prove parity.
// Expectations are literals derived from the
// fixtures and the observed behavior, never from
// the code under test.
// ------------------------------------------------

/// One SSE `data:` payload carrying a content
/// delta (the framing is added by the drip stub).
fn sse_content(text: &str) -> String {
    serde_json::json!({"choices": [{"delta": {"content": text}}]}).to_string()
}

/// Read one stub request fully (headers, then the
/// body per Content-Length) — the same discipline
/// as `ai_stub`'s inline reader.
fn stub_read_request(stream: &mut std::net::TcpStream) {
    use std::io::Read;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut body_at = None;
    while body_at.is_none() {
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    body_at = Some(p + 4);
                }
            }
            Err(e) => panic!("ai drip stub: reading the request head: {e}"),
        }
    }
    if let Some(at) = body_at {
        let head = String::from_utf8_lossy(&buf[..at]).to_string();
        let len: usize = head
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .and_then(|v| v.trim().parse().ok())
            })
            .unwrap_or(0);
        while buf.len() < at + len {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) => panic!("ai drip stub: reading the request body: {e}"),
            }
        }
    }
}

/// A stub whose LAST connection is a slow drip:
/// earlier connections are served the `full`
/// responses verbatim (as `ai_stub` serves them);
/// the final connection gets a stream head, the
/// `drip_events` payloads, and then a multi-second
/// stall before the stream closes — so a test can
/// cancel a genuinely in-flight stream at a chosen
/// point. Returns the base URL.
fn ai_stub_drip(full: Vec<String>, drip_events: &[String]) -> String {
    use std::io::Write;
    scrub_proxy_env();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let drip_events: Vec<String> = drip_events.to_vec();
    std::thread::spawn(move || {
        for resp in full {
            let (mut stream, _) = listener
                .accept()
                .expect("ai drip stub: accepting a full-response connection");
            stub_read_request(&mut stream);
            stream
                .write_all(resp.as_bytes())
                .expect("ai drip stub: writing the scripted response");
            stream.flush().expect("ai drip stub: flushing the response");
        }
        let (mut stream, _) = listener
            .accept()
            .expect("ai drip stub: accepting the drip connection");
        stub_read_request(&mut stream);
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .expect("ai drip stub: writing the stream head");
        for ev in &drip_events {
            stream
                .write_all(format!("data: {ev}\n\n").as_bytes())
                .expect("ai drip stub: writing a drip event");
        }
        stream.flush().expect("ai drip stub: flushing the drip");
        std::thread::sleep(std::time::Duration::from_secs(3));
        // The panel has long since cancelled; the
        // late close is ignored either way.
        let _ = stream.write_all(b"data: [DONE]\n\n");
        let _ = stream.flush();
    });
    format!("http://{addr}/v1")
}

/// Poll the drain until `pred` holds (a streamed
/// fragment has landed), panicking after ~5s.
fn ai_wait_until(m: &mut Model, what: &str, pred: impl Fn(&Model) -> bool) {
    for _ in 0..500 {
        m.poll_ai_events();
        if pred(m) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

// ---- C3.1: local slash commands -----
//
// Command discovery and dispatch in the AI chat
// input. The UI-independent registry and its
// matching tests live in `crate::commands`; these
// tests cover the panel side: keyboard navigation,
// completion, dismissal, local execution of each
// registered command, no chat dispatches (the revised E1/B3 network contract), and
// the preservation of ordinary chat behavior
// around slashes.

/// Type a full command into the chat input and run
/// it with Enter.
fn c31_run(m: &mut Model, text: &str) {
    type_text(m, text);
    press(m, KeyCode::Enter);
}

/// The drawn rows joined with spaces and runs of
/// whitespace collapsed: a phrase that wraps across
/// rows reads as the phrase a user scanning the
/// wrapped text sees.
fn c31_e2_squash(lines: &[String]) -> String {
    lines
        .join(" ")
        .replace(['│', '█', '─', '╭', '╮', '╰', '╯'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ---- C3.1 E3 corrective round -----
//
// Hana's E3 reproduced what the E2 tests could
// not see: the predictive fit-gate's geometry is
// not the real draw geometry. The real app draws
// into an INLINE viewport of `desired_height()`
// rows (capped at ~80% of the terminal height),
// so the E2 helper's full-terminal-height frames
// overstated the transcript by a row at heights
// 8–11, and a second Ctrl+T dispatched GET+POST
// with the charge clause cut or absent — in the
// suggestions, the dropdown and the plain panel —
// plus a width off-by-one at 20 wide. The remove
// arm's second Delete was ungated entirely. The
// fix replaces prediction with presentation: the
// draw itself records, on the arm, that the
// complete essential disclosure was rendered
// (operation + target + the size at that draw),
// and only that presentation authorizes the
// second press. These tests draw the real way:
// `term_size` is the terminal size and the frame
// height is `desired_height()`.

/// Draw at the real inline viewport height for a
/// terminal of (w, h): `term_size` set to (w, h),
/// frame height = `desired_height()` (twice, so
/// the second draw renders with settled geometry).
fn c31_e3_draw(m: &mut Model, w: u16, h: u16) -> Vec<String> {
    m.term_size = (w, h);
    let fh = m.desired_height();
    let _ = draw_text(m, w, fh);
    let fh = m.desired_height();
    draw_text(m, w, fh)
}

fn c32_settings(m: &Model) -> &SettingsState {
    m.ai.settings.as_ref().expect("the settings view is open")
}

/// Draw at a presenting size (80x24, real inline
/// viewport) so the draw records the selected
/// setting's presentation (C3.2 E1/B2): mutation
/// keys (←/→/Enter) execute only on a setting a
/// draw has actually presented — tests that change
/// a setting establish that presentation here,
/// the way the C3.1 E4 round taught the arm tests
/// to draw before confirming.
fn c32_e1_present(m: &mut Model) {
    let _ = c31_e3_draw(m, 80, 24);
}

// ---- L4.3c.1: repository metadata and editor repository bar ----

fn l4c1_git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn l4c1_repo_root(tag: &str) -> gev_ai::temp::TestDir {
    let dir = gev_ai::temp::TestDir::new(&format!("gev-l4c1-{tag}"));
    l4c1_git(&dir, &["init", "-q"]);
    l4c1_git(&dir, &["config", "user.email", "test@example.com"]);
    l4c1_git(&dir, &["config", "user.name", "Test"]);
    dir
}

fn l4c1_commit_all(dir: &std::path::Path, msg: &str) {
    l4c1_git(dir, &["add", "-A"]);
    l4c1_git(dir, &["commit", "-qm", msg]);
}

fn l4c1_model_at(path: &std::path::Path) -> Model {
    let display = path.to_string_lossy().into_owned();
    let profiles = rrg::tier2::LazyProfiles::new(None);
    let loaded = match outline::process_file(&display, &profiles) {
        Ok(loaded) => loaded,
        Err(_) => panic!("temp repo file must outline"),
    };
    Model::new(loaded)
}

/// A temporary repo with one committed nested source file,
/// opened as a model with its initial metadata collected.
fn l4c1_repo_model(tag: &str) -> (Model, gev_ai::temp::TestDir, std::path::PathBuf) {
    let dir = l4c1_repo_root(tag);
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let file = sub.join("sample.rs");
    std::fs::write(&file, "fn a() {\n    x();\n}\n").unwrap();
    l4c1_commit_all(&dir, "init");
    let mut m = l4c1_model_at(&file);
    m.wait_for_repo_metadata();
    (m, dir, file)
}
